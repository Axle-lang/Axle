# Refactor & maintenance 🔧

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table saying which file each id lives in
> is in [`README.md`](README.md).

*Technical debt with identical behaviour. No change to the observable surface.*

---

### 10. Maintenance refactors

#### 10.1 Oversize files (> 450 LoC) — split needed

The cap is that of `axle_internal_lint`'s `file-too-long` (CONV-017), which scans only
`.rs` files; a `.axle` file over the cap is invisible to the rule, so the ones taken up
here are read off the stdlib by hand. The demo programs under `examples/`
also exceed the cap and are not listed: they are sample sources, not shipped
surface.

Repro for the whole table: `for f in $(find crates/5-stdlib/axle_stdlib/axle -name '*.axle'); do n=$(wc -l < "$f"); [ "$n" -gt 450 ] && echo "$n $f"; done | sort -rn`.

A verdict of **one subject** means the file reads as a single responsibility the
cap misprices; a verdict naming a seam is a CONV-018 split, and is soft
(judgement, not a rule the lint can hold).

| File                                          | LoC | Recommendation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/text/text.axle`             | 1397 | One subject: the free functions over the primitive `string` its module doc names. Its single class, `StringBuilder` (a mutable byte buffer, the last third), is where a seam would be if one were wanted; the free functions are not. |
| `axle_stdlib/axle/io/io.axle`                 | 1161 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Soft/judgement item. |
| `axle_stdlib/axle/text/json.axle`             | 842 | CONV-018 split along the two surfaces its own module doc names: validation (`jsonValidate` + the recursive-descent parse) and the stringification helpers (escape / quote / primitive converters). Soft/judgement item. |
| `axle_stdlib/axle/collections/hashmap.axle`   | 694 | One subject: one pure-Axle SwissTable `HashMap<K, V>`; the private `__*` helpers are its own internals. |
| `axle_stdlib/axle/numeric/math.axle`          | 637 | > **To reconfirm:** file absent from the previous table; recommendation to be read from the file. |
| `axle_stdlib/axle/net/net.axle`               | 600 | One subject: the TCP transport (`Wire`, `Socket`, `ServerSocket`, `InetAddress`) plus the two stream adapters, whose whole job is to carry `std/io`'s method shapes exactly so conformance stays a one-word change — adapters beside the socket that mints them. |
| `axle_stdlib/axle/collections/arraylist.axle` | 691 | One subject: one `ArrayList<T>`; the `__introsort*` / `__radixSort` family is the private sort backend of the same buffer. |
| `axle_stdlib/axle/text/boxing.axle`           | 692 | One subject: the radix (binary / hex / octal) surface the primitive-method table has no row for, plus the two static-utility facades (`Float`, `Char`) it likewise does not admit. |
| `axle_stdlib/axle/io/path.axle`               | 572 | One subject: `Path` and the lexical helpers it is built from; the ISO C stdio bindings are a confinement inside it, not a second subject. |
| `axle_stdlib/axle/concurrent/concurrent.axle` | 657 | CONV-018 split along the five groups its section banners name (async, locks & conditions, channels, atomics, synchronization aids): 11 classes + 2 traits in one file. Soft/judgement item. |
| `axle_stdlib/axle/time/datetime.axle`         | 508 | One subject: UTC calendar time over `i64` millis, with `LocalDateTime` as its single class. |
| `axle_stdlib/axle/text/version.axle`          | 489 | One subject: SemVer 2.0.0 parse / validate / compare — free functions over one grammar, no class. |
| `axle_stdlib/axle/text/url.axle`              | 455 | One subject: RFC 3986 percent-encoding plus best-effort component decomposition — free functions, no class. |
| `axle_stdlib/axle/net/httpcall.axle`          | 451 | One subject: one request built and sent, with `HttpRequest` as its single class. |

**Where**: the `.axle` files of the table, under `crates/5-stdlib/axle_stdlib/axle/`.
**Docs**: `docs/internal/stdlib/io.md` (surface `std/io`) ; `docs/internal/stdlib/` for the rest.
**Proposal**: `io/io.axle` and `text/json.axle` split along the surfaces their module doc
names (CONV-018); `concurrent/concurrent.axle` along its five banners;
the others remain one subject each, but their size is to be reread, not corrected.
**Proof**: `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (frozen shape of the metadata) and
`cargo test -p axle_cli --test integration` remain green; `cargo build -p axle_stdlib`
with no orphan symbol.
**What blocks**: the threshold is a judgement (the `file-too-long` rule does not read the `.axle` files);
each split changes the `use` paths of the users of `std/io` and `std/concurrent`.
**Size**: M for `io` and `concurrent`, S for `json`, to be reread for the rest.
**Depends on**: `docs/` (surface `std/io`) if the public paths change.

#### 10.2 Folder re-clustering proposed

Open remainder: `axle_codegen_lower/src/ctx/` holds `cleanup/` (the `Cleanup`
dispatcher and the shared order of the clean-exit and unwinding chains) and `cleanup_chain.rs` (332 lines, the
flush methods on `ProgramCodegen`). These are a **mechanism**, not a carrier: their
natural family is `exit/`, where the body-exit chain already lives. What holds them
back is scope: their readers are `runtime/synchronized.rs` and
`exceptions/{throw,unwind,post_call_check}.rs`. Repro:
`git grep -ln 'cleanup_chain\|ctx::cleanup' -- crates/3-codegen/axle_codegen/src`.

**Where**: `crates/3-codegen/axle_codegen_lower/src/ctx/cleanup/{dispatch,mod,steps}.rs`,
`crates/3-codegen/axle_codegen_lower/src/ctx/cleanup_chain.rs` ;
readers `crates/3-codegen/axle_codegen_lower/src/runtime/synchronized.rs`,
`crates/3-codegen/axle_codegen_lower/src/exceptions/{throw,unwind,post_call_check}.rs`.
**Docs**: `docs/internal/codegen/` (body-exit page) > **To reconfirm:** exact page.
**Proposal**: move the clean-exit mechanism to `exit/`; `ctx/` keeps only the carriers. The readers then import the chain from `exit/`.
**Proof**: `cargo test -p axle_cli --test integration` (compile-and-run corpus, double-free tripwire) remains green; the `git grep` repro above no longer returns `ctx::cleanup`.
**What blocks**: the scope of the readers (three modules outside `ctx/`), not the shape of the folder.
**Size**: S.
**Depends on**: none.

#### 10.4 Visibility refactor

**Where**: `crates/3-codegen/axle_codegen_lower/src/ctx/program_codegen.rs:200`
(`ProgramCodegen::state`, `pub(crate)`) ; `crates/3-codegen/axle_codegen_lower/src/ctx/emit_state.rs`
(`EmitState` fields `pub(crate)`, around line 427).
**Docs**: `docs/internal/codegen/` (carriers `ProgramCodegen` / `EmitState`).
**Proposal**: make the fields private and go through methods on the carrier (CONV-010), one per family of access.
**Proof**: `cargo test -p axle_cli --test integration` remains green; the repro below gives the same count before and after the migration.
**What blocks**: the invasiveness — the accesses are numerous and spread across all of `axle_codegen/src`. Repro: `git grep -c 'cg\.state\|self\.state' -- crates/3-codegen/axle_codegen/src`.
**Size**: L (mechanical, wide).
**Depends on**: none.

#### 10.5 Pipeline build vs CLI duplication

The prefix `lex / parse / sema::analyze_with_opts` is copied more than twice:
`crates/6-tools/axle_cli/src/pipeline/mod.rs` (`analyze_capturing`, which goes through `tokenize_with_source`),
`crates/5-stdlib/axle_stdlib/build.rs` (`axle_lexer::tokenize`), and the callers in `axle_runtime/build.rs`, `axle_mcp` and `axle_lsp`. Extracting the
prefix into an `axle_frontend` crate would deduplicate it, but a build script cannot
depend on `axle_cli`: the new crate remains the only route.
Reconsider if the duplication produces a divergence; today all paths call `analyze_with_opts` directly.

**Where**: see above.
**Docs**: `docs/internal/overview/` (pipeline) > **To reconfirm:** exact page.
**Proposal**: a single front-end entry point (`lex → parse → analyze`) provided by a low-layer crate, called by all consumers.
**Proof**: `cargo test -p axle_cli --test integration`; `cargo build -p axle_stdlib`
produces the same bitcode set as before.
**What blocks**: the new crate (build scripts vs `axle_cli`), and the layer to choose.
**Size**: M.
**Depends on**: none.

#### 10.6 DRY helpers

Mechanical opportunities; each is a single-PR refactor that
removes duplication across passes.

- **Walk + try-rewrite glue of sema's rewriters.** The macro
  `bottom_up_rewriter!` does not exist; the duplication, for its part, remains: 55 files of
  `crates/2-sema` call `walk_hir_expr_mut` (repro:
  `git grep -l walk_hir_expr_mut -- crates/2-sema | wc -l`). `BlockReacher` already exists
  in `crates/0-base/axle_hir/src/visitor/rewrite.rs`. A single helper
  (macro or function over `walk_hir_expr_mut`) generates the visitor and the recursion.
- **"Current function" context copied into the LSP.** `crates/6-tools/axle_lsp/src/navigation/goto.rs`
  (`Finder`) and `crates/6-tools/axle_lsp/src/navigation/references.rs` (`CursorClassifier`,
  `Collector`) each carry an ad hoc `current_fn: Option<FunctionId>`. A common base visitor
  carries it once.
- **`Slot<'ctx>` trait** (C1), low priority. `LocalSlot` / `ParamSlot`
  (`crates/3-codegen/axle_codegen_lower/src/state/slot.rs`) remain two enums.
  To do only if a third kind of slot (captured, backed by a phi) appears.

**Docs**: `docs/internal/sema/` (rewriting passes) > **To reconfirm:** exact page.
**Proposal**: a single bottom-up rewrite helper and a single "current function" visitor.
**Proof**: `cargo test --workspace` green (including `axle_internal_lint`); the IR tests
of the `axle_cli --test integration` corpus remain green, because the rewrite must change nothing in the output.
**What blocks**: nothing conceptual; the volume of files touched.
**Size**: M.
**Depends on**: none.

#### 10.7 Naming + visibility opportunistic cleanups

One low-priority remainder, to pick up opportunistically:

- **Documentation of the cross-crate `pub const`** — `crates/0-base/axle_common/src/abi/fn_name.rs`
  carries most of its `pub const` without `///` (a trailing `//` instead).
  A line-by-line sweep is needed to measure the gap. Priority S3, separate workstream.
  **Proof**: `axle_doccheck` (`cargo test --workspace`) remains green.
  **Size**: M. **Depends on**: none.

#### 10.8 Runtime — memory SSOT

Remainder of the responsibility audit on the `axle_runtime` side: three places where the
same decision is taken several times.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs` (`align_up` l.120,
`MAX_FREELIST_CHUNKS = 8` l.38), `crates/4-runtime/axle_runtime/src/mem/recycle/block_cache.rs`
(`class_bytes` l.183, `DEPTH_CAP = 64` l.69), `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs`
(`round_up_to_huge` l.176), `crates/4-runtime/axle_runtime/src/concurrency/frame_pool.rs`
(`BUCKET_CAP = 1024` l.58) ; on the codegen side, `crates/3-codegen/axle_codegen_lower/src/alloc/heap.rs`.
**Docs**: `docs/internal/runtime/` (memory, recyclers) ; `docs/internal/memory/tiers/overview.md`.

- **Two overflow disciplines for rounding to a power of two.**
  `align_up` (bare addition, bounded by `CHUNK_SIZE`), `class_bytes` and
  `round_up_to_huge` (saturating). A common helper parameterised by the discipline
  removes the risk that a fourth copy picks one at random.
- **Three ceilings of thread-local caches** for one same policy (each thread
  recycles into its own cache, bounded): `MAX_FREELIST_CHUNKS`, `DEPTH_CAP`, `BUCKET_CAP`.
  A common `BoundedFreeList` would make the policy explicit per site.
- **Size class of `shared_alloc` recomputed at runtime** (`class_bytes` /
  `class_index`) whereas `sizeof(T)` is an LLVM constant at the call site. Both are
  already `const fn`; what remains is to move the formula into `axle_common::limits`
  so that the call site folds it.

**Proof**: `cargo test -p axle_cli --test integration` (double-free tripwire) and the
runtime's `mem/` unit tests, red without the fix if a discipline diverges.
**What blocks**: nothing architectural; the choice of discipline per site remains to be settled.
**Size**: S (rounding), M (common cache), S (size class).
**Depends on**: none.

---

#### 6.6 Other open codegen items

**Where**: `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/{call_args,consts,downcast,instruction,type_family}.rs`
(`ScalableVector`) ; `crates/3-codegen/axle_codegen_lower/src/{alloc/arena_alloc.rs,builtins/strings.rs,builtins/string_clone.rs,loops/idiom.rs}`
(`byte_gep` without proof) ; `crates/3-codegen/axle_codegen_lower/src/{mod.rs,expr/mod.rs,expr/leaves/mod.rs,stmt/mod.rs,alloc/mod.rs,runtime/mod.rs}`
(`allow(unused_imports)`) ; `crates/3-codegen/axle_codegen_lower/src/mem/new_array.rs` (`// SAFETY:`).
**Docs**: `docs/internal/codegen/` (builder kernel, `byte_gep`) > **To reconfirm:** exact pages.
**Proposal**: each sub-item below is closed by its own action (see line by line).
**Proof**: `cargo clippy --workspace --all-targets -- -D warnings` (unnecessary allows);
`cargo test -p axle_cli --test integration` green.
**What blocks**: see each sub-item.
**Size**: S to M depending on the sub-item.
**Depends on**: none.

- `BasicTypeEnum::ScalableVectorType` / `BasicValueEnum::ScalableVectorValue`:
  `match` arms that silently depend on the LLVM SVE types. They live
  in the kernel, the only crate that still names inkwell's enums. Repro:
  `grep -rn ScalableVector crates/3-codegen/axle_codegen_llvm_kernel/src`. Blocked as long as
  inkwell does not gate these variants behind a feature; alternative, an
  `unimplemented_unreachable_branch!`.
- **`byte_gep` remains the raw `unsafe` gate** while each element GEP carries a
  proof (`IndexProof`). Six sites open `unsafe { cg.ir().byte_gep(...) }`,
  each with its concrete `// SAFETY:`. What is missing is a mechanism that makes the
  assertion checkable. Closing requires extending the kernel's `bounds` to a byte
  offset: a design change, not a cleanup. Future guard: the shape lint
  `raw-cond-br-outside-region`, applied to `byte_gep`.
- **`#[allow(unused_imports)]` on six wiring files.** The pattern is explained
  once, at `axle_codegen_lower/src/expr/mod.rs:36-38`, and nowhere else. Point the
  other five to this explanation, and verify that each re-exported symbol still has
  a consumer in a child module.
- **Triage of the `as usize` casts not done.** Most of it is `Id.0 as usize` (benign). Two
  classes to sort: a `len()` or a count reduced to a smaller type (`try_from`,
  or a justification naming the bound of `axle_common::limits`), and a literal
  narrowed below 64 bits (go through `int_eval` `fits`). The 32-bit case is closed by
  declaring 64 bits only, with the same `compile_error!` as `axle_runtime`
  (`exception/native_throw.rs`). Repro: `grep -rn " as usize" crates/2-sema crates/3-codegen`.
- **No gate holds "one `unsafe` = one `// SAFETY:`".** All the `unsafe` of
  `crates/3-codegen` carry one today, but nothing guarantees it. Remedy: an
  `axle_internal_lint` pass over the syntax tree (not a `check_*.sh`), with the
  red/green fixtures of `tests/passes.rs`. And name the constant of `axle_common::limits`
  that makes the product `count × sizeof` non-overflowing, in the two `// SAFETY:` of
  `mem/new_array.rs`.
- 32-bit not supported: the `u64` cache keys mitigate the immediate problem;
  full support requires a sweep of the targets.
- **`spawn` thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)** re-does by hand
  the `malloc + zero-init + constructor call` sequence that `alloc/heap.rs::lower_alloc`
  owns for `new T()`. Placing the RTTI label is already shared (`cg.stamp_tag`)
  and the `malloc` goes through `cg.emit_struct_malloc`. The zero-init and ctor steps remain.
  **What blocks**: decoupling `lower_alloc` from its HIR argument source (the thunk
  holds LLVM values already unpacked, not HIR).
#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `new_array` (`crates/3-codegen/axle_codegen_lower/src/mem/new_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`crates/3-codegen/axle_link/src/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`crates/2-sema/axle_sema_lowering/src/hir_builder/tables/names.rs:104`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.
- `runtime_attrs::CATALOG` (`crates/3-codegen/axle_codegen_lower/src/optimization/attrs/runtime_attrs/plan.rs`)
  keys its attributes by **symbol name**, which reads like the name-derived-fact landmine but is not one: it describes the frozen
  runtime library and libc, not a per-program fact, so no sema pass can
  disagree with "`malloc` returns noalias". Its hand-copied golden matrix is
  debt, not a risk — do not re-open it as a CONV-001 violation.

**Where**: the paths above.
**Docs**: `docs/internal/codegen/binary/linker.md` (timeout, "Limits / Uncabled");
`docs/internal/sema/lowering/type-resolution.md` (`IdTable`).
**Proposal**: each sub-item is a documented exception. The ledger reopens it only if the named blocker disappears (see line by line). > **To reconfirm:** `IdTable::freeze`
and `runtime_attrs::CATALOG` carry no active blocker; if they are not open workstreams, both bullets go.
**Proof**: `catalog_matches_golden_attribute_matrix_exactly` (plan.rs) remains green for
the golden matrix; the `assert!` of `IdTable` is tested by the `axle_sema` suite.
**What blocks**: `new_array` awaits
an opt-in flag; the link timeout awaits a `wait-timeout` dependency or a pipe+thread.
**Size**: S (each sub-item taken alone).
**Depends on**: none.

---

#### 15.7 LSP handler taxonomy (optional)

**To move:** `tooling.md` (the LSP workstream is already held there, see `§7` and `lsp-roadmap.md` P0).

**Where**: `crates/6-tools/axle_lsp/src/lib.rs` (list of flat `pub mod`), modules
`goto.rs`, `references.rs`, `rename`, `diagnostics`, `requests`; folders already done:
`crates/6-tools/axle_lsp/src/completion/`, `hover/`, `inlay_hints/`, `signature_help/`,
`semantic_tokens/`, `code_actions/`.
**Docs**: `docs/internal/lsp/tree.md`.
**Proposal**: fold the remaining flat handlers (about thirty modules) into
folders per handler, with a stable internal interface for the Salsa hook point.
**Proof**: `cargo test --workspace` green (including the `axle_lsp` tests); no
regression of hover or goto in the LSP corpus.
**What blocks**: the Salsa decision (LSP workstream); folding alone brings nothing and
touches every top-level module.
**Size**: M.
**Depends on**: Salsa decision (LSP).

`axle_lsp` keeps its handlers as flat top-level modules. The optional
step is foldering each dispatcher handler into `handlers/{hover,
completion, goto_def, code_action, …}.rs` with a stable internal
contract, so the Salsa layer can plug in per-handler.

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
  `axle_codegen_lower/src/types/table.rs:234` maps `HirType::TypeParam(_)` to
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
  `crates/0-base/axle_hir/src/expr/call_target.rs:36` — `method_index: u32` indexes
  `HirTypeDef::Trait.methods`. CONV-016 wants a newtype; no neighbour can
  be swapped for it today, so this is low value, but a second bare index of
  the same shape would be silently interchangeable. Fold into whoever
  touches the dispatch target next.

**Where**: `crates/3-codegen/axle_codegen_lower/src/alloc/refcount/inc.rs` and `dec.rs`
(`if let HirExprKind::Param(pid) = &inner.kind`) ; `crates/3-codegen/axle_codegen_lower/src/types/table.rs:234` ;
`crates/0-base/axle_hir/src/expr/call_target.rs:36` ; lint `crates/7-dev/axle_internal_lint/src/passes/kind_match_outside_dispatcher.rs`
(visits only the `match` arms and `matches!`).
**Docs**: `docs/internal/codegen/` (refcount, type mapping) ; `docs/internal/codegen/` `type-mapping.md` > **To reconfirm:** exact path.
**Reference audit**: `.claude/audit/contract/CONTRACT_GENERIC_MONO_KEY_2026-07-13.md`
(F2, S2 latent), `.claude/audit/contract/CONTRACT_METHOD_VTABLE_DISPATCH_2026-07-13.md` (F2, S3).
**Proposal**: (1) stamp the skip of the net-zero increment on the node
`RefcountInc` / `RefcountDec` (sema `refcount_balance`), so that codegen reads a boolean;
(2) extend the lint to the form `if let HirExprKind::… = &e.kind` with a red/green pair;
(3) a typed refusal for a residual `TypeParam`, or a check that fixes the assertion
"never called"; (4) a newtype for `method_index`.
**Proof**: red/green fixtures of `tests/passes.rs` (lint); `cargo test -p axle_cli --test integration`
remains green; a test red without the refusal of the `TypeParam` (template body emitted).
**What blocks**: (1) a stamp that sema does not yet emit (inter-crate); (3) the decision
refusal or check; (4) no neighbour can be swapped today.
**Size**: M (1, 3), S (2, 4).
**Depends on**: sema `refcount_balance` for (1).

### 22.4. Two HIR→CFG descents are not run on `cfg::descent` 🟢

`axle_hir_facts::cfg::descent` holds the shared structured descent, and two passes
drive it: `drop_insertion::local_cfg` and
`loop_bounds_hoist::unconditional` (fn `unconditional_accesses`; `every_iteration`
is only a test name). Two others still drive the kernel's `StructuredBuilder` themselves —
`hir_analyses::bounds_redundancy::scan` and
`hir_analyses::relational::cfg`, exactly two, no third — and they
**already diverge**: three readings of the same language that agree neither on
their coverage nor on their structure.

- Coverage divergence: `scan` models `ForOf` (as a `while` over the iterable, `scan.rs:274-277`), the relational one does not (it falls into its default arm, `stmt.rs:151`). The relational one models `throw` as a terminator
  (`graph/cfg/stmt.rs:54-59`); thirteen cleanup statements (`stmt.rs:135-147`),
  `ReclaimSlot` handled separately in the place spine (`stmt.rs:123-127`).
- **`relational::cfg` *is* in two stages**, and that is the point that changes everything:
  `build_units` walks the pass over a **clone** of the body
  (`relational/dataflow/units.rs:70-71`), then phase 4 — "the only mutable
  walk, and the only place the real body is touched" (`relational/mod.rs:229`)
  — walks the **real body** again (`mod.rs:243-244`), and the two are paired by
  the **same** counter `access_ix`, reset at each walk, with the comment "The counter advances in both phases so the numbering stays
  aligned" (`graph/cfg/expr.rs:103-125`). The `//!` that the entry cited speaks of
  the absence of a list *parallel to the graph*, not of the absence of a second
  *walk*: the phase that the entry believed proper to `scan` is **common to
  both**.

**What holds them back, in the order in which it blocks:**

1. **The shared obstacle — the second mutable walk paired by access
   number.** Both walk the body twice: one walk that *records* each indexed access, one that *stamps* the
   `BoundsCheckPolicy` of those the analysis elected, paired by the fact that the n-th access of the second walk is the n-th of the first. `descend` yields only a `BuiltCfg` over an **immutable** body: it has no second mutable phase, and giving it one by duplicating the evaluation order in a twin `DescendMut` recreates the divergence being removed. A single order, described once and consumed in both directions, is needed — **and this mechanism does not exist
   today**.
2. **The obstacle specific to `relational` — the vocabulary of `Part`.** The
   relational pass needs *polarised* assumption nodes (`if (i < n)` proves
   `i < n` in one branch and `i ≥ n` in the other, cf.
   `graph/cfg/wire::assume_payload(cond, truth)`), and `cfg::descent` strikes
   `guard_true`, `guard_false`, `exit_join` and the branch junctions all
   under the same opaque `Part::Synthetic` (`descent.rs:250-266, 380`). A
   consumer cannot distinguish "the arm that is true for this condition" from
   "a junction". Opening it requires a variant that names the guard and its
   polarity (`Part::Guard { cond, truth }`), and it must also cover the `if`
   case, where `descent` mints **no** synthetic node because the arms
   *are* the condition node (`descent.rs:241-246`). It is a small and
   well-defined extension — the real prerequisite of that migration.

**A third divergence, of structure rather than coverage**: `descent`
joins an `if` through `close_branch`, which mints a junction node
(`descent.rs:250-254`), whereas `scan` and `relational` join through
`Frontier::union` **without a node**, making the *next* node the junction
(`scan.rs:268`, `stmt.rs:78`). All three readings are valid; none is a
defect, but a shared version must decide which one the common door adopts.

**This is not a correctness defect, and it must be said so that the line is not
reread as one**: the two passes are *must* analyses that **bail** on everything they do not model (`scan.rs:292-295`,
`stmt.rs:151-154`), and *bail* counts as a kept guard. Their outputs
(`BoundsCheckPolicy`) are independent — neither consumes the other's graph —
so three different graphs for the same HIR cannot produce a wrong result: each is internal to its pass and each is conservative. The
cost is the **duplication** and the risk that a fourth reading appears, not
a miscompile.

And doing it "with identical behaviour" means keeping their set of refusals as it is through `Descend::admits` — widening it would change which functions receive an answer, in a bounds-elision pass, which is decided with its own measurements and not as a side effect of a sharing. The guard of that measurement exists: `bounds_redundancy_ir.rs` and `relational_bound_ir.rs` on the integration side, which must render the **same** number of elided guards before and after.

**Named prerequisite, not yet investigated**: `relational::width_stamp::stamp(program, …)`
(`relational/mod.rs:205`) mutates the program **between** the walk over the clone and the
walk over the real body. If that mutation ever reordered an indexed access,
the pairing by `access_ix` would designate the wrong access — a silent miscompile
in the analysis. No defect observed and no repro to date; to be read on the day
this pass touches the structure of the `Index` nodes.

**Where**: `crates/2-sema/axle_hir_facts/src/cfg/descent.rs` (`plan()` l.251-260,
`Part::Synthetic` for `guard_true` / `guard_false` / `exit_join`) ;
drivers `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/reclaim/local_cfg.rs`
and `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/unconditional.rs` ;
self-driven walks `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/bounds_redundancy/scan.rs`
(`new_build` l.111), `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/graph/cfg.rs`
(`new_build` l.137), `.../relational/dataflow/units.rs` (`build_units`, clone of the body),
`.../relational/run.rs` (stamp), `.../relational/graph/cfg/wire.rs` (`assume_payload`) ;
kernel `crates/2-sema/axle_sema_kernel/src/relational`.
**Docs**: `docs/internal/sema/analyses/` (bounds, relational) > **To reconfirm:** exact pages.
**Proposal**: a single descent order described once, consumed in both directions
(recording then stamping); `descent` receives a `Part::Guard { cond, truth }` variant
before `relational` migrates.
**Proof**: `crates/6-tools/axle_cli/tests/integration/bounds_redundancy_ir.rs` and
`relational_bound_ir.rs` render the **same** number of elided guards before and after.
**What blocks**: (1) the second mutable walk paired by access number does not exist
in `descend`; (2) the `Part` vocabulary does not distinguish guard from junction.
Named prerequisite, not yet investigated: `relational::width_stamp::stamp` (`relational/mod.rs`) mutates the
program between the walk over the clone and the walk over the real body; to be read on the day
this pass touches the structure of the `Index` nodes.
**Size**: L.
**Depends on**: none; the migration of `relational` depends on the `Part::Guard` variant.

## §31. `int_eval` folds a shared fact under a policy 🟢

`axle_sema_base/src/int_eval/` folds a literal expression into `i64` under an overflow policy, and `hir_passes/const_fold` reads it precisely so that
"the same overflow / division-by-zero rules that drive the overflow check of a `let` also decide what is folded" — a single-answer requirement, stated
in prose and held only by the one `use`.

It does not descend into `axle_hir_facts` as is: the overflow policy
*is* a decision, and criterion (2) of that crate refuses it. What would descend
is the part that is not one — the folding itself — the policy remaining
a parameter of the calling site. To settle before moving anything.

**Where**: `crates/2-sema/axle_sema_base/src/int_eval/{mod,limits}.rs` (folding) ;
consumer `crates/2-sema/axle_sema_passes/src/hir_passes/numeric/const_fold.rs` (`use crate::int_eval`) ;
two other foldings: `hir_builder/type_def/enum_.rs` (`eval_const_int`, width i64/i128 documented
differently) and `hir_builder/expr/binary/arith.rs` (`eval_const_arith`) > **To reconfirm:** these two paths.
**Docs**: `docs/internal/sema/lowering/` (type resolution, constants) > **To reconfirm:** exact page.
**Proposal**: extract the folding alone into an L0 crate; the overflow policy remains
a parameter of the calling site (criterion 2 of `axle_hir_facts` refuses it as a decision).
**Proof**: `crates/2-sema/axle_sema/tests/invariants.rs` and the `int_eval` tests; the
folded literals remain identical over the `tests/samples/compile_pass` corpus.
**What blocks**: the overflow policy is a decision, so it does not descend with the folding.
**Size**: S.
**Depends on**: none.

## §32. `HirProgram` carries side tables 🟡

52 public fields, 45 of them collections, **10 of them keyed by `HirNodeId`** —
carrying notably an `Interval` and three `Dbc`, that is to say abstract-domain state on the contract crate.

`axle_hir::verdict` argues against exactly this shape: "a side table
keyed by `HirNodeId` does not travel with a cloned subtree — the clone gets
fresh ids the table has no entry for (the fact is lost) while the old id may be
reissued to an unrelated node (the fact is transplanted onto it)". The crate
hosts the argument and the counter-example.

Splitting `HirProgram` / `HirFacts` settles nothing: these are the same tables with
the same keys, hence the same danger, and only the name of the responsibility changes.
The useful work is **table by table**, one question each: why is this
fact not a field on the node? The answer is sometimes good (codegen needs a
lookup at the scale of the program, `call_site_unwind_cleanups`),
sometimes not. The ten are not handled together.

**Where**: `crates/0-base/axle_hir/src/program/mod.rs` (struct `HirProgram`, l.64) ;
`crates/0-base/axle_hir/src/program/fingerprint.rs` (`hash_side_tables` enumerates the fields) ;
`crates/0-base/axle_hir/src/build/id_refresh.rs` (`NodeIdRemap`, bridge).
**Docs**: `docs/internal/overview/` > **To reconfirm:** exact page (`axle_hir` verdict).
**Proposal**: one decision per table: a field on the node, or a justified table
(program-wide lookup). Four tables keyed by `HirNodeId` are written
twice (`nonneg_values`, `assume_suppressed`, `discharged_faults`, `call_site_unwind_cleanups`)
— to be handled with `tooling.md` §16.6.
**Proof**: `hash_side_tables` (fingerprint) must cover each table added or removed;
`crates/2-sema/axle_sema/tests/invariants.rs` remains green.
**What blocks**: the per-table question, not a single action; a split
`HirProgram` / `HirFacts` changes only the name.
**Size**: L (one table at a time: S each).
**Depends on**: `tooling.md` §16.6 (duplicate writes).

## §35. A program-wide derivation is redone up to nine times 🟢

`axle_hir_facts::ownership::retention::OwnershipFacts::build` walks the whole
program (call resolution, ownership table per parameter, plus the interprocedural
saturation of `param::store_away`). Its per-stage reconstruction by reader is
**intentional**: the header of `crates/2-sema/axle_hir_facts/src/ownership/retention.rs`
says "one build per reader … rewrites leave a stale table". What remains to be redone
is `TypeIndices::compute` (see the sites below), and `escape/mod.rs`
(`stamp_escapes`, `promote_stack_allocations`) which builds twice between stages.

This is not a divergence — it is the same answer recomputed, so the cost
is compilation time and nothing else. The shape of the fix is not
a cache: it is a place where the fact lives once for the duration of a run.
`OwnershipFacts` is the hard case, and for a stated reason: it keeps a
self-contained snapshot because it survives a mutable borrow of the program.

**Where**: `TypeIndices::compute` recomputed at `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/zero_init.rs`
(l.38), `crates/2-sema/axle_sema_passes/src/hir_checks/ctor_field_init/no_constructor.rs` (l.24),
`crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/exception_check.rs` (l.69),
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/driver.rs` (l.72),
`.../drop_insertion/moved_out.rs` (l.541), `crates/3-codegen/axle_codegen_lower/src/ctx/program_codegen.rs` (l.394) ;
`escape/mod.rs` (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/mod.rs`, `stamp_escapes`, `promote_stack_allocations`).
> **To reconfirm:** line numbers to reread; `handover/entry.rs` and `call/resolve.rs` (DtorIndex) not re-verified.
**Docs**: `docs/internal/sema/analyses/` (escape, ownership) > **To reconfirm:** exact page.
**Proposal**: one index table per run, set once and read by the stages; the
only form that works is a place where the fact lives for the duration of a run.
**Proof**: `cargo test -p axle_cli --test integration` (teardown corpus) remains green;
the outputs of `escape` identical before and after.
**What blocks**: `TypeIndices<'hir>` borrows the program, so it cannot be stored
on `HirProgram`; `OwnershipFacts` keeps a self-contained snapshot (it survives a mutable borrow).
**Size**: M.
**Depends on**: none.

## §80. An LLVM type is minted at the lowering site, not requested from the mapper 🟡

`crates/3-codegen/axle_codegen_lower/src/types/mod.rs` (`HirTypeMapper`, with `types/table.rs`) is the `HirType` → `BasicTypeEnum` door
— it holds the cache of named layouts, the handle classes (`i32` registry handles), the tagged `T | null`, the traits without a layout of their own. It is not
the only one producing LLVM types.

> **To reconfirm:** the counts in the table below have moved; rerun the repro before relying on them.

Repro: `for p in '.int_type(' '.int_type_of(' '.bool_type()' '.pointer_type(' '.fn_type(' '.fn_type_void('; do printf '%s %s\n' "$(git grep -o -F "$p" -- crates/3-codegen/axle_codegen/src | wc -l)" "$p"; done`.

| form | sites | what it carries |
|---|---|---|
| `.int_type(` | 1 | a storage width chosen in place |
| `.int_type_of(` | 5 | an ABI width — array header slot, exception class id, RTTI tag, refcount count |
| `.bool_type()` | 8 | the `i1` of a predicate |
| `.pointer_type()` | 40 | the opaque pointer, which comes from no `HirType` |
| `.fn_type(` | 37 | a signature assembled in place |
| `.fn_type_void(` | 36 | the same, without return |

Raw inkwell forms are no longer called at this level: neither `iN_type()`,
nor `ptr_type(`, nor `struct_type(`, nor `float_type(`, nor `void_type()`, and
`array_type` goes through the mapper (`types.rs::HirTypeMapper::array_type`). The
only `i64_type()` remaining in the crate is in a comment.

**This is not a violation of CONV-001**, and it must be said so that the
entry is not reread as one: CONV-001 explicitly admits that a `&HirType` is data that codegen reads to choose its LLVM types. The cost
lies elsewhere — a signature assembled by hand may name one width and build
another, which is only signalled at `module.verify()`, far from the site. The case
`crates/3-codegen/axle_codegen_lower/src/builtins/bits.rs` is closed
(`BitIntrinsicRow::of` is a total match, covered by `test_every_registered_row…`).

**What is now held**: the runtime object headers, and the table
`abi::runtime_fn` (`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs`) catalogues (repro:
`git grep -c -F 'RuntimeFnDef {' -- crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs`). An array, string or
`Shared<T>` header is read through a kernel door that takes its offset *and* its width
from the same block of `axle_common::limits`, so no site can any longer reach the
right slot at the wrong width. The `__type_id` tag follows the same rule through
doors on the codegen side (`rtti_tag`), the kernel being unable to decide which slot
carries it without naming a family of classes — which R-09 refuses it.
`declare_runtime` builds the signature from the table's row instead of receiving it from
the site. The guard between sites that already existed did not see
this case: it compares a declaration with what the *first* site had requested,
so all the sites agreeing with one another and all disagreeing with the runtime
passed. What the table does not cover remains open — the LLVM intrinsics
and the SIMD symbols by form, which have no row and do not want one.

**What blocks**: nothing conceptual, but the scope is not a single action. These calls are not all the same thing — the width of the *runtime ABI*
(`i64` slot, `i32` refcount counter, `i1` predicate, opaque `ptr`, and the `*_KIND` values that `int_type_of` takes as argument) comes from no `HirType` and has no business in the mapper, whereas a site that provides the representation of a `HirType` should go through it. Separating the two is the work; placing a door before doing so would merely move the problem.

**And the question not to be confused with that one**: having the kernel speak
in `HirType` is refused by R-09, and not for its form. `axle_codegen_llvm_kernel` is worth
what it is worth because its tests mount a toy LLVM module in ten lines;
if it named `HirType`, testing a region of blocks would require fabricating HIR, and a φ bug would hide behind a sema policy bug.

**Where**: `crates/3-codegen/axle_codegen_lower/src/types/mod.rs` and `types/table.rs` ;
`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs` ;
`crates/3-codegen/axle_codegen_lower/src/ctx/runtime_decl.rs` (building the signature from the table's row).
**Docs**: `docs/internal/codegen/` (type mapping, runtime interface) > **To reconfirm:** exact pages.
**Proposal**: separate, in the mapper, the widths that come from a `HirType`
(they go through it) from the runtime ABI widths (`i64` slot, `i32` refcount, `i1`, `ptr`
opaque, `*_KIND`) that go through the kernel's doors. The LLVM intrinsics and the
SIMD symbols by form remain outside the table.
**Proof**: `cargo test -p axle_cli --test integration` green; the guard between sites
(declaration compared with the runtime, not with the first site) remains red without the fix.
**What blocks**: the scope is not a single action. Placing a door before the separation
would move the problem. R-09 forbids the kernel from speaking in `HirType`.
**Size**: M.
**Depends on**: none.

## §0.05 — Deferred adoptions and remainders of the front-end campaigns 🟢

**Deferred adoptions** (identical semantics when done, low gain):
`LocalMinter` (`crates/2-sema/axle_sema_passes/src/hir_passes/temp_local.rs`, exists; still to
reconfirm the adoption by drop_insertion / materialize_temps);
`snapshot_then_stamp` (6 analyses, borrow guarantee); the seed / write-back
of `LowerCtx` (borrow + double counter); `stamp_each_function`; the
owned-string-decl near-duplicate collector (leak-critical); on the codegen side,
`thunk_counter` → `IdAllocator`.

**Deferred (with reason, scoped path)**:
- **Stdlib metadata F1**: full fix = `generic_body: Option<HirFunction>` → shallow
  export struct (removes the drift channel; the canary is only partial). Massive (mirror
  of the whole HIR tree).

**Confirmed blocked / disproportionate (investigated finely, not fixed)**:
- **VECTOR shuffle-via-variable**: requires const-evaluating the initialiser of a variable **at the site
  of the check in `hir_builder`**, whereas `const_fold` runs *after* (hir_passes) → infrastructure absent
  at that point. Edge case (latent codegen).
- **GENERICS B6 (cache key = `Debug`)**: non-bug (the derived `Debug` is injective
  today). Fix "structural key" = cascade of `Eq`+`Hash` over `HirType` and everything
  it contains (`FunctionSig`/`ArraySize`/…), OR a hash key with **collision risk** (worse).
  Disproportionate for a smell.
- **VISITOR choke-points**: even the simplest walker (`break_continue`) has a
  **nuanced per-variant semantics** (a `ForLoop` visits init/cond/update at *outer* depth, the body at *inner* depth) — a uniform `is_loop()` classifier
  **would change the behaviour**. A per-walker refactor is high-risk (memory safety),
  not a mechanical swap. Latent (no triggerable hole).
- **CROSS F1**: "shallow export struct" for `generic_body` = frozen mirror of **the whole
  HIR tree** (body = `HirBlock`/`HirStmt`/`HirExpr`), enormous. The `size_of` canary remains
  the pragmatic guard.
- **RUNTIME S3-1**: same verdict as **Stdlib metadata F1** above — a four-layer fix
  plus a schema bump for a bounded leak.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/temp_local.rs` (`LocalMinter`) ;
`crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/generics.rs` (monomorphisation key, `Debug`) ;
`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (`stdlib_metadata_shape_is_pinned_to_schema_version`,
the `size_of` canary) ; `crates/3-codegen/axle_codegen_lower/src/loops/idiom.rs` ; `.claude/audit/contract/`.
**Docs**: `docs/internal/sema/lowering/stdlib-generic-monomorphisation.md`.
**Proposal**: each "Confirmed blocked" entry remains a documented decision; an
adoption (`LocalMinter`, `snapshot_then_stamp`, `IdAllocator` for `thunk_counter`) is done
alone, with identical semantics, if it reduces a copy.
**Proof**: `stdlib_metadata_shape_is_pinned_to_schema_version` remains green; `cargo test
--workspace` for the adoptions.
**What blocks**: Stdlib metadata F1 and CROSS F1 require a mirror of the whole HIR tree
in `stdlib_meta.bin` (schema bump, positional bincode); VECTOR shuffle-via-variable
requires a const-evaluation at `hir_builder`, before `const_fold`.
**Size**: L (F1), S (adoptions).
**Depends on**: Stdlib metadata F1 depends on the `CURRENT_SCHEMA_VERSION` bump.

**To move:** `features.md` for "Stdlib metadata F1" and "CROSS F1" (contract openings
stdlib/HIR, not iso-behaviour refactor). The rest stays here.

## §81 — Collections that own a class element: the reclaim machinery closes in one block 🟡

**To move:** `bugs.md` (leaks and double-free avoided by construction: a
bug entry, not a refactor debt; the entry stays here until the move).

Several leaks and one fragile signal hang on the same gap, and close
together or not at all. None is a double free: each hole leans towards
the leak, by construction.

**Owned-class generalisation.** The mechanism exists for the `string` element and
for `Shared<U>`: leaf `ArrayElementCleanup::FreeString`, instance stamp
`HirProgram::owned_string_array_fields` read by `synth_destructors`, and node
`HirStmtKind::ReclaimSlot { place, cleanup }` inserted before each overwriting store
by `element_reclaim::insert_reclaim_and_mark_moves` under the public-mutator
gate.

What is done: the owned-class route exists. `ArrayElementCleanup::classify`
returns `DtorThenFree` for `HeapOwned<Classe>` **against a proof** (tests
`test_classify_owned_class_with_evidence_destructs_each_slot` and
`test_classify_owned_class_without_evidence_releases_no_slot`), `ReclaimSlot`
is emitted before an overwriting store, and `insert_return_incs`
(`element_ownership.rs`) increments the `return` of a strong `Shared` projection:
the `pop` half is closed.

What remains: the instance gate (`element_reclaim::insert_reclaim_and_mark_moves`
under the public-mutator gate, `owned_string_array_fields` for the `string` alone) —
removing it requires the single-owner guarantee on the caller side
(`container_acquire` detaches only a `string`), the length swept by the
destructor (below) and a read surface that does not return a slot the
collection owns.

**Element exit: `removeAt` remains.** It takes the element into a local
**before** reallocating, and the new buffer no longer contains it, so the `return`
cannot be a read of the slot; the container's reference leaves with the
abandoned buffer, which `free_array` releases bare, and the receiver emits nothing. The
full-capacity sweep remains: it reads the length of the buffer and not `len`.
Closing `removeAt` requires either bounding the sweep (`0..len`), or inc'ing the
local explicitly; the two halves close together or not at all.

**The rehash-before-grow residue.** `ArrayList`/`HashMap`/`HashSet<Shared<U>>`
add/get/iterate/grow/rehash/set/removeAt are sound
(`instantiate::element_ownership` inc + destructor dec, drop-counter samples).
The surviving leak is on the **abandoned buffer**, not on an overwrite.
`clear` (reset of the metadata) leaves the element
*unreachable but alive* in the buffer (`remove` releases the slot it retires, and is out of this entry); only the full-capacity sweep of the destructor frees it. When a `__rehashInto` / `__growTo` runs before, it copies only the **live** entries, and the abandoned buffer is
released **bare**: bound to a local (`oldData` / `oldMeta` / `oldKeys` / `oldVals`) and released at scope exit without per-element cleanup. The drop-counter repros
(`HashMap<i32, Shared<Guard>>`, a shared cell) give: clear alone → 10/10; clear + forced grow → 48/50.

**Re-measurement required.** These counts come from one-off runs. What the
measurement must show, for the entry to hold: the number of missing `drop()` calls
in each of the three forms, the gap between them which designates the abandoned buffer
as the sole culprit, and the unchanged count given by the variant binding
each dead slot to a local.

Not repairable from `.axle` — the same repros show that binding each dead slot
to a local in `__rehashInto` (`let deadVal : V = oldVals[i];`) changes
nothing (48), because a carried body bypasses `refcount_balance`, and `element_ownership` stamps only
**parameter stores**. Closing it requires one dec per element on the abandoned
buffer plus a nulling of the moved slots, so that the null-skip of the
sweep makes the two halves disjoint.

**The `internal_helper_fids` signal — unreachable today, proven, but its
reachability half is already wrong.** The signal marks every method called
from a sibling. Enumerated: HashMap/HashSet → {`__rehashInto`, `__insertRaw`};
ArrayList → {`__growTo`, `indexOf`, `sort()`, `sortDescending`,
`__introsortDescending`, `__floorLog2`, `__introsort`, `__reverseRange`, `__swap`,
`__heapSort`, `__partition`, `__insertionSort`, `__siftDown`, `__radixSort`}.
The set already contains **three public methods** — `sort()` and
`sortDescending()` (reached from the overload `sort(dir : Sort)`) and `indexOf`
(reached from `contains`).

The signal is *necessary but imprecise*. Necessary: without it `__insertRaw`
would be inc'd and would over-count at each rehash. Imprecise: the three public methods
are misclassified, and this costs nothing only because the **per-store filter** absorbs it — none of them stores an element received as a parameter.
`__insertRaw` is the only member that takes an element as a parameter and stores it,
and its single caller `__rehashInto` passes `oldKeys[i]` / `oldVals[i]` — `Index`
reads, hence moves. `ArrayList.set` reaches its slot through
`setUnchecked`, which descends to the **same** `Assign` → `HirLValue::Index` node
(only `check` differs), and therefore keeps its inc.

The margin is one natural method: an `addAll` / `putAll` / copy constructor calling `self.put(…)` files `put` into the internal set, removing from it
its inc **and** its reclaim at *each* call — including direct user calls — hence a double free. The fix by origin is interprocedural
(a parameter is moved-into iff each intra-class call site passes an `Index` read of the storage) and requires one further fact: whether the source buffer is
*abandoned*, since an `addAll` reading a live foreign container must **not** decrement its source.

**An element of owned class whitewashed by a call leaks without diagnostic.**
`put(dst, src[0])` takes the object out of the view of `drop_insertion::elem_ownership`, which then disqualifies both buffers: neither walks its slots, the object leaks.
This is the safe direction — the double free is closed by construction
(`ArrayElementCleanup::classify` cannot name `DtorThenFree` without proof) —
but the leak is silent. Closing it requires an interprocedural summary "this
callee takes possession of the argument". The form `setUnchecked(dst, j,
getUnchecked(src, i))` falls on the same side, for the same reason: the proof rests
on the occurrences of the buffer, not on `BoundsCheckPolicy`.

**The "field" face of the element proof is asserted, not derived.**
`hir_passes::synth_destructors::field_cleanup` passes `objects: SlotOwnership::Owned`
for every `T[]` field, on the single-ownership argument (a field is filled only
by an `own` / `new` value — a borrow is E0513). The argument holds for the
value of the field; it is not checked for any of its **slots**. No measured form
breaks it today (`a.items[0] = b.items[0]` between two classes yields a single
`drop()`): the same deny-by-default analysis, extended to a field, would replace it
with a proof. **Re-measurement required** for this claim: it is a `drop()` counter on one form, to be redone against a corpus that has grown, and
a single `drop()` remains what the measurement must show.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`
(`insert_element_incs`, `insert_return_incs`, `internal_helper_fids`),
`crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/element_reclaim.rs`,
`crates/0-base/axle_hir/src/stmt/element_cleanup.rs` (`ArrayElementCleanup::classify`),
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/fields/field_plan.rs`
(`string_elem_ownership`), `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`.

**Docs**: `docs/internal/stdlib/collections.md`, `docs/internal/memory/ownership/`.

**Proposal**: the instance gate extends to `HeapOwned<Classe>[]` once the
single ownership is proven on the caller side; `removeAt` bounds its sweep to `0..len`
or increments its local; the abandoned buffer of a rehash receives one dec per
element before its bare release. The `internal_helper_fids` signal becomes an
interprocedural analysis (a parameter is moved-into iff each intra-class call site
passes an `Index` read of the storage, and if the source buffer is
abandoned).

**Proof**: the `ArrayList` / `HashMap` / `HashSet` drop-counter samples on
`Shared<Guard>` (a shared cell counting the `drop()`s), in
`tests/samples/compile_pass/collections`, and the
`test_classify_owned_class_*` tests of `element_cleanup.rs`. A re-measurement on a clean tree
must show the missing `drop()` count in each of the forms.

**What blocks**: the single-ownership guarantee on the caller side; a carried body
bypasses `refcount_balance` and `element_ownership` stamps only parameter stores, so binding each dead slot to a local is not enough. The
`put(dst, src[0])` whitewashes ownership (silent leak, safe direction) and
requires a summary "this callee takes possession of the argument".

**Size**: L.

**Depends on**: none. Removing the gate follows the drop-counter validation on a clean tree.

## §165 — A task handle is a bare `i64` throughout the runtime 🟢

No `TaskHandle` newtype exists. The runtime passes the handle of a task, a
coroutine, a timer or an IO operation as a bare `i64`: `axle_await(handle: i64)`,
`current_task_handle`, `TaskIdentity::handle`, `Waiter::Task { handle: i64, home }`,
the `TaskTable` (`HashMap<i64, TaskEntry>`), and the reactor's arming key.
A widened `i64` result and a handle are therefore interchangeable for the
Rust compiler.

The handle carries an owner tag in its high bits and a sequence in its low bits (`handle_bind::mint_handle`; `owner_of` reads them). A newtype must therefore
carry these bits, not just an `i64`. The codegen invariants `AWAIT_HANDLE_NOT_INT` and `CANCEL_HANDLE_NOT_INT` (`error/msg/invariants/concurrency.rs`)
and diagnostic E0729 (`handle_type_not_portable`) state in black and white "handle
i64 by ABI contract": the change rewrites these three texts along with it.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/task/handle_bind.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/task/side.rs`.

**Docs**: `docs/internal/concurrency/handle-space.md`, `docs/internal/runtime/modules/concurrency.md`.

**Proposal**: a `#[repr(transparent)]` newtype on the Rust side that carries the owner tag; the `extern "C"` boundary keeps `i64` and converts it at entry;
an `axle_internal_lint` pass refuses a parameter or field `handle` / `*_handle` of type `i64` under `concurrency/` outside the `extern "C"`. This pass does not exist
(the `VestigialHandle` pass looks only at the Axle side).

**Proof**: the integration suite `cargo test -p axle_cli --test integration` on
the spawn / await / cancel samples; the lint pass must go red on a parameter
`handle: i64` outside `extern "C"`.
> **To reconfirm:** no unit test of `handle_bind` checking the tag has been located.

**What blocks**: the C boundary. Codegen passes and receives `i64`s, and the
reactor keeps the key in the kernel's user word. The change touches every
`extern "C"` signature of the runtime and every module of `concurrency/`: it is done
in one dedicated pass.

**Size**: L.

**Depends on**: none.

## §188 — `io_abandon` holds a socket → keys index beside that of the reactor 🟢

`concurrency/coro/io_abandon.rs` keeps, per thread, the set of keys that this thread
has armed for each socket — at arming, re-arming, disarming, forgetting abandoned keys and at teardown — in order to know what to return when a
`close()` on another thread posts the socket to it. The reactor already holds the same
information in its own table: two indexes of the same fact, written in five
places.

What exists: the reactor can count the keys armed on a socket
(`keys_armed_on`, `crates/4-runtime/axle_reactor/src/queue.rs`) and return them without
removing the registration (`axle_reactor_forget_dropped`, `crates/4-runtime/axle_reactor/src/lib.rs`).
`disarm(socket)` (`queue.rs`) removes the kernel registration without returning the keys.
`io_abandon` therefore keeps its own socket → keys index (`KeysBySocket`,
`note_socket_released`, `take_abandoned_keys`), and `io_poller::release_whole`
chains disarming and `note_socket_released`: two indexes for one same fact.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/io_abandon.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/coro/io_poller.rs`,
`crates/4-runtime/axle_reactor/src/lib.rs`, `crates/4-runtime/axle_reactor/src/queue.rs`.

**Docs**: `docs/internal/concurrency/io-reactor.md`.

**Proposal**: a reactor entry `axle_reactor_disarm_into(socket, out, cap) -> i64`
that counts, then fills, then removes the registration in one call; `io_abandon` reads
the keys from the reactor instead of tracking them, and disappears.

**Proof**: the `io_poller` abandonment contract tests (test file to be
located), unchanged, and the disappearance of the `io_abandon` index.

**What blocks**: nothing structural; the reactor must accept a primitive that
counts and removes in the same call, with no window in which a key is
armed without being returned.

**Size**: S to M.

**Depends on**: none.

## §189 — The export rule for waits is written once per build script 🟢

The stdlib derives the `@wait(parks)` fact from its functions by fixed point over its
modules (`crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs`,
`derive_module`); the runtime exports the declaration alone from its own
`build.rs`. Both give the same answer as long as no body of `runtime/lang` reaches
a native that parks, but the rule lives in two places. The per-trait dispatch rows are
re-keyed: `build_by_trait` in sema
(`crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/trait_dispatch_rows.rs`, consumed
by `async_check` and `may_throw`) and `rows_by_trait` in `wait_export.rs`. The engine
exists (`derive_with_known_parks`); it is not exposed at the build output.

**Where** : `crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/trait_dispatch_rows.rs`.

**Docs** : `crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md` (entry 63, field `wait`).

**Proposal** : a gate `exported_waits(&[HirProgram], …)` in `axle_hir_facts`,
which relies on the sema trait rows and is called by both build scripts.

**Proof** : a unit test of this gate, which makes `Parks` exported by a library
function reaching a native parked by a trait receiver.

**What blocks** : nothing structural; the gate must live in a layer that
the two build scripts can link.

**Size** : S.

**Depends on** : none.

## §190 — The carrier pool size policy lives in `host/cpu_count.rs` 🟢

**To decide** : the documentation of `host/` (`docs/internal/runtime/README.md`, l. 65-106)
deliberately assigns the size to `host/` ("what the compiler cannot
know"), which contradicts the direction of this entry. Decide before any move,
and rewrite the documentation if the policy migrates.

Today: the policy lives in `host/cpu_count.rs` (`default_count`,
`MIN_CARRIER_COUNT`, `MAX_CARRIER_COUNT`, `from_env`, and `carrier_count`
l. 62, `pub(crate)`). `carrier/registry.rs:114` holds only a `carrier_count` function
that delegates: it is the only remainder of the separation.

**Where** : `crates/4-runtime/axle_runtime/src/host/cpu_count.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`,
`crates/7-dev/axle_internal_lint/src/passes/env_read_is_primed.rs`.

**Docs** : `docs/internal/runtime/README.md` (l. 65-106), `docs/internal/runtime/modules/concurrency.md`.

**Proposal** (if the decision leans toward the registry): move the policy
(bounds and default) into `carrier/registry.rs` and keep in `host/` only the host fact
`hardware_threads`. Otherwise, remove the delegation and write in the
documentation that `host/` carries the policy.

**Proof** : `env_read_is_primed` green after the move, without a new allow-list
entry.

**What blocks** : the design decision above; the move touches
`carrier/registry.rs`, `thread/os_thread.rs` and the pass `env_read_is_primed`, whose
table names `cpu_count` as a priming site.

**Size** : S.

**Depends on** : none.

## §191 — Runtime symbol names written out in invariant messages 🟢

Four codegen sites still write the symbol name in the message of their `expect_*`:
`crates/3-codegen/axle_codegen_lower/src/alloc/arena_finalizer.rs:76`
("axle_arena_finalizers_len answers an i64 count"), `alloc/transitions.rs:72` and
`mem/new_array.rs:342` ("axle_shared_alloc returns a pointer"),
`ops/magic_div.rs:162` (`axle_sdiv_magic`, a struct return). The symbol comes from
`axle_common::abi`, the message copies it: a rename leaves a message that lies.

Done: the module `axle_codegen_lower/src/runtime/returned.rs` exists (`of_call` / `narrow`,
which take the `symbol::*` constant and refuse through `msg::runtime_return_wrong_kind`),
and the prefetch message no longer names the symbol (`PREFETCH_HOST_QUERY_NO_VALUE`).
The four `expect` calls close by going through `returned`; `magic_div` additionally
requires a `Struct` kind in `RuntimeReturn`.

**Where** : the four sites above, `crates/3-codegen/axle_codegen_lower/src/runtime/returned.rs`,
`crates/3-codegen/axle_codegen_lower/src/error/msg/invariants/memory.rs`.

**Docs** : `docs/internal/codegen/runtime-interface/runtime-calls.md`.

**Proposal** : every return read goes through `returned::of_call` / `narrow`, and the
message no longer copies the name.

**Proof** : `cargo test -p axle_cli --test integration` green (the shared-allocation
and magic-division samples), and `cargo test -p axle_codegen` for the error message;
a lint pass over the text of the `expect` messages must go red on the four sites
before the fix.

**What blocks** : nothing; the guard does not exist (`inline_symbol_literal` reads only
literals in argument position, not the text of `expect` messages).

**Size** : S.

**Depends on** : none.

> **To reconfirm:** `builtins/string_clone.rs` is listed by the original entry; the site has not been relocated.

## §192 — `axle_coro_is_done` does not say the question it asks 🟢

`axle_coro_is_done` (`symbol::CORO_IS_DONE`, `crates/0-base/axle_common/src/abi/symbol.rs`)
answers "is it safe for consuming this handle not to block?" — the re-entry guard of the
machine — which is narrower than what the HIR node `HirExprKind::HandleIsDone` names,
and than the word "done": an absent handle answers ready. The name says nothing of it; the
documentation of `symbol.rs` (near `TASK_IS_ALIVE`) and `docs/internal/concurrency/handle-space.md`
are the only things that recall it.

**Where** : `crates/0-base/axle_common/src/abi/symbol.rs`,
`crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs` (the `CORO_IS_DONE` line, l. 417),
`crates/4-runtime/axle_runtime/src/concurrency/coro/create.rs` (`axle_coro_is_done`),
the label `LL_HANDLE_IS_DONE` of `axle_codegen_lower::labels`.

**Docs** : `docs/internal/concurrency/handle-space.md`.

**Proposal** : rename the symbol, the node and the label with the question they
ask (for example "is the handle ready to be consumed without blocking").
ABI rename: the `runtime_fn` catalogue, the runtime definition and the lowering
change together.

**Proof** : the `runtime_fn` catalogue green after the rename, and no occurrence of the
old name (`grep` over `crates/` and `docs/internal/`).

**What blocks** : nothing functional; the symbol is part of the ABI and the change
must be atomic.

**Size** : S.

**Depends on** : none.

## §200 — The runtime module graph is only checked in pairs: its long cycles are seen by nothing 🟡

The `runtime-module-cycle` rule of `axle_internal_lint`
(`crates/7-dev/axle_internal_lint/src/passes/runtime_module_cycle.rs`, table `LISTED`
l. 33) refuses a cycle of **two** runtime modules outside its list, which only
shrinks. It does not see a cycle of three modules or more. The graph is already
extracted (`runtime_module_graph.rs`: `ModuleGraph::of`, `mutual_pairs`, `unreached`),
so the only thing missing is the measurement of the strongly connected components:
`carrier`, `wait`, `thread_finish`, `thread` and `coro` share one (the carrier drain
reads the task table, the end of a thread waits through `wait_until`, and driving
a wait takes a carrier step).

**Where** : `crates/7-dev/axle_internal_lint/src/passes/runtime_module_cycle.rs`,
`crates/7-dev/axle_internal_lint/src/passes/runtime_module_graph.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/wait/drive.rs`.

**Docs** : `docs/internal/runtime/modules/concurrency.md` (`os_thread` imports nothing from `wait` nor
`carrier`; the cycle goes through `thread_finish`).

**Proposal** : a rule on the size of the largest strongly connected component,
with a ceiling that can only go down. The ceiling is fixed at the current state
once the architecture decision is taken.

**Proof** : a fixture `alpha → beta → gamma → alpha` that the rule must refuse, and an
acyclic fixture that it must accept (`crates/7-dev/axle_internal_lint/tests/passes.rs`).

**What blocks** : a decision by `@arch` on the park hot path — the inversion
`wait → carrier` (the wait would receive its park primitive through a contract instead
of naming `carrier::run_step`) — does it cost anything on the fast park path?
Without this decision, a ceiling can only freeze the current state.

**Size** : M.

**Depends on** : §201 (folding the modules changes the graph).

## §201 — Some root runtime modules live in a folder that has its own `mod.rs` 🟢

`lib.rs` declares at the crate root, through `#[path]`, files that sit in a
folder whose `mod.rs` is another module: `carrier_id`,
`carrier_registry`, `carrier_deference` (in `concurrency/carrier/`),
`task_side`, `task_table`, `handle_bind` (in `concurrency/task/`),
`coro_round`, `coro_scheduler`, `io_poller` (in `concurrency/coro/`),
`thread_finish`, `spawn_args`, `spawn_latch`, `os_thread` (in
`concurrency/thread/`). The folder says "submodule", the module path says
"neighbour": a reader who follows `crate::carrier::…` does not find
`carrier_registry`, and a link `[`crate::carrier::registry`]` does not resolve.

**What blocks** : folding each one as a child of its folder can recreate a pair that the
`runtime-module-cycle` rule refuses — `task_side` made a child of `task` recreates
`carrier ↔ task`, since the carrier names the task face — so each move requires
re-checking the graph module by module, and some will have to stay neighbours
(or leave the folder).

**Guard** : `cargo run -p axle_internal_lint` green after each move, with no new line
in `LISTED`; and, once all are handled, a pass that refuses a `#[path]` in `lib.rs`
pointing into a folder that has its own `mod.rs`.

**Where** : `crates/4-runtime/axle_runtime/src/lib.rs` (the `#[path]` lines, including
`carrier_registry` l. 155, `coro_round` l. 176, `task_side` l. 284, `thread_finish` l. 294,
`io_poller` l. 204), `crates/4-runtime/axle_runtime/src/concurrency/carrier/`,
`concurrency/task/`, `concurrency/coro/`, `concurrency/thread/`.

**Docs** : `docs/internal/runtime/modules/concurrency.md`.

**Proposal** : fold each root module into its folder as a child, when the graph allows it;
the modules that would create a refused pair stay neighbours, and `lib.rs` no longer carries
a `#[path]` to a folder that has its own `mod.rs`.

**Proof** : `cargo run -p axle_internal_lint` green after each move, with no new line in
`LISTED`; the `#[path]` refusal pass (absent today) goes red on the current `lib.rs` before
the fix.

**Size** : M.

**Depends on** : §200 (the cycle graph decides which modules may fold).

## §228. The HIR traversal discipline: a walk hole, an audit of `matches!`, a descent parity 🟡

Three moves, of decreasing value, all preventive — a partial walk is a silently partial
analysis.

- **The hole in walks with three loop forms.** `check_no_hir_stmt_walk_wildcard`
  requires the exhaustive enumeration from **3** variants,
  `check_no_manual_full_hir_walk` rejects a full walk only from **4** :
  a traversal that covers exactly three forms (`While` / `DoWhile` / `ForLoop`
  without `ForOf`) passes both, and the analysis claims to "handle all loops"
  while missing `for x of range` — codegen then reads a default fact, possibly wrong.
  Remedy: an exhaustive helper `for_each_loop_body` in `axle_hir`, which the analyses
  call instead of each enumerating its own subset; adding a loop form then breaks
  **one** helper. This is what `ControlFlowRef::for_each_branch` already does for
  branches — the model exists.
- **The `matches!` that govern a safety decision.** A
  `matches!(…kind, …)` sometimes serves as an **implicit exhaustive allow-list**
  ("if it is one of these forms, it is safe; otherwise we ignore it"): a variant
  forgotten there is an escape, release or guard-elision decision taken by omission,
  invisible to the compiler as to the watchdog (which only looks at the shape of the
  `match`, not at what is done with it). Targeted audit of the `matches!` whose result
  governs an escape, a release or an elision.
- **The parity of `visit` / `visit_mut` / `rewrite`.** Three descent skeletons coexist in
  `axle_hir/src/visitor/`; a field descended by the immutable one and forgotten by the
  mutable one means that a pass which rewrites misses a subtree that a pass which reads
  sees very well. Nothing checks it. The useful minimum is a parity test: on a witness
  program covering all variants, the set of `HirNodeId`s visited by `walk_hir_*` and by
  `walk_hir_*_mut` is identical.

Verified state: `for_each_loop_body` does not exist; the `ControlFlowRef` model is in
`crates/0-base/axle_hir/src/expr/project.rs`; no parity test `visit` / `visit_mut` exists
(only `IdCollectorMut` in `crates/0-base/axle_hir/src/visitor/mod.rs`); the two guards exist:
`tools/watchdogs/check_no_hir_stmt_walk_wildcard.sh` (threshold at 3 loop variants) and
`tools/watchdogs/check_no_manual_full_hir_walk.sh` (threshold at 4).

**Where** : `crates/0-base/axle_hir/src/visitor/mod.rs`, `crates/0-base/axle_hir/src/expr/project.rs`,
`tools/watchdogs/check_no_hir_stmt_walk_wildcard.sh`, `tools/watchdogs/check_no_manual_full_hir_walk.sh`.

**Docs** : `docs/internal/overview/watchdogs.md`.

**Proposal** : an exhaustive helper `for_each_loop_body` in `axle_hir` that the analyses
call instead of enumerating their subset; a parity test on a witness program covering
all variants (the set of `HirNodeId`s visited by `walk_hir_*` and `walk_hir_*_mut`
is identical); an audit of the `matches!` that govern an escape, a release or an
elision.

**Proof** : the parity test must go red if a descent forgets a field on the mutable side;
the fixture of `check_no_manual_full_hir_walk` must reject a walk with three loop forms
once the threshold is lowered (to verify in `test_watchdogs.sh`).

**Size** : M.

**Depends on** : none.

## §229. `for_lsp()` is an exclusion list, and a comment has outlived its function 🟡

`PipelineConfig::for_lsp()` (`hir_passes/config.rs`) starts from `for_optional(true)`
then **disables by hand** the passes that rewrite or delete expressions (`inline_trivial`,
`ctor_inline`, `factory_inline`, `dce`, `peephole`,
`strength_reduce`, `auto_vectorize`, `self_tail_call`, `licm`,
`const_propagate_let`, `cse`, `safe_field_narrow`, `gather_prefetch` — the list grows
with each pass added). Each exclusion carries today a good reason in a comment, but
safety rests on the memory of whoever adds a pass: the day a pass that rewrites
expressions is added without being added **here**, compilation passes, the CLI tests
pass, and the LSP breaks silently — hover and go-to-def return `None` on the rewritten
expressions, without the least error. Remedy: each transform declares whether it
preserves the source spans, and `for_lsp()` enables only those that do — a pass
added without declaring it is **OFF in LSP by default**; the default lands on the
right side.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/config.rs` (`for_lsp` l. 295,
`TransformsToggle::for_optional` l. 231, test `lsp_preset_disables_inline_trivial`).

**Docs** : `docs/internal/sema/pipeline/config.md`.

**Proposal** : each transform declares whether it preserves the source spans; `for_lsp()`
enables only those that do. A pass added without declaration is disabled in LSP by
default.

**Proof** : a fixture compiled in LSP mode whose span index covers all the source
positions of a witness program; a pass that declares its span property
wrongly must go red.

**Size** : M.

**Depends on** : none.

## §241. The reserved traits of `collections.axle` describe a contract that no shipped container honours 🟡

`axle/collections/collections.axle` declares `trait Iterator<T>`, `Collection<T>`,
`List<T>`, `Set<T>` and `Map<K, V>` — named contracts in which a class opts in with
`: Trait`, and whose conformance check requires the full set of
methods. None of the three shipped classes implements one (`class
ArrayList<T> {`, `class HashMap<K, V> {`, `class HashSet<T> {`, no supertype),
and **three of their signatures contradict the shipped surface** :

| trait | declares | the shipped container |
|---|---|---|
| `List::get(index)` | `T ! IndexOutOfBoundsException` | `ArrayList::get` → `T \| null` (`arraylist.axle:154`) |
| `List::set(index, v)` | `T ! IndexOutOfBoundsException` | `ArrayList::set` → `bool` (`:215`) ; the old contract is `replace` (`:247`) |
| `Map::get(key)` | `V ! NoSuchElementException` | `HashMap::get` → `V \| null` (`hashmap.axle:387`) |

The trait `List<T>` therefore describes the surface **from before** the 0.15.0 break, and
it is that which `docs/public/recipes/collections.md` had copied. Decide: align the traits
on what the containers do, or remove them if they serve no user class — and bring
`docs/internal/stdlib/collections.md` to the same state, whose section
"Reserved traits" presents them as the surface that
conformance enforces.

**Where** : `crates/5-stdlib/axle_stdlib/axle/collections/collections.axle` (the traits),
`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`,
`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`,
`crates/5-stdlib/axle_stdlib/axle/collections/hashset.axle`.

**Docs** : `docs/internal/stdlib/collections.md` (sections "Reserved traits" and
"Limits / Uncabled", which still say that the traits are declared with no class that
implements them).

**Proposal** : either align the trait signatures on the shipped surface (`get` returns
`T | null`, `set` returns `bool`, `Map::get` returns `V | null`), or remove the traits
that no user class uses. In both cases, the doc follows.

**Proof** : the `compile_pass` samples of the collection; a sample that declares `: List<T>`
on a user class must compile (or be rejected) according to the
choice.

> **To reconfirm:** the line numbers of the signatures (`arraylist.axle:154`, `:215`,
> `:247`, `hashmap.axle:387`) have not been related to the current file.

**Size** : S.

**Depends on** : none.

## §267 — Three walks of the `catch` frames, three coverage relations 🟡

`exception_check` (stack `catch_stack` of identifiers), `EdgeScan`
(`HashSet<TypeId>` tested against the **declared** `throws` of the callee) and
`CallEffectPass` (ranks tested against the actual **mask**) each keep their own
stack of frames. The relations are not the same: a callee that `await`s a dynamic
class and declares `! Boom` is "covered" for `EdgeScan` and "not covered" for
`call_effects` (the unnamed escape is never covered). No observable defect today —
only the mask is read — but it is the trap of the next pass that reads the
other one. A single frame type in `axle_hir`, with a single function "is this
class covered", removes the
divergence.

**Guard** : a test that builds an `await` callee under a `try` and requires the three
walks to render the same verdict.

Verified state: the question "is this class covered?" already exists as one function in
`axle_hir` (`caught_here`, `crates/0-base/axle_hir/src/query/exception_coverage.rs`,
l. 73), but the three walks keep their own stack and do not call it.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/exception_check.rs`
(`visit_try_catch`, frame stack), `crates/2-sema/axle_hir_facts/src/call/from_hir.rs`
(`EdgeScan`), `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs`
(`CallEffectPass`), `crates/0-base/axle_hir/src/query/exception_coverage.rs`.

**Docs** : `docs/internal/sema/checks/` (the exceptions walk).

**Proposal** : a single frame type in `axle_hir`, with a single function "is this class
covered", read by the three walks.

**Proof** : a test that builds an `await` callee under a `try` and requires the three
walks to render the same verdict.

**What blocks** : no observable defect today (only the mask is read); the work is
prevention.

**Size** : M.

**Depends on** : none.

## §268 — `HirCallTarget::Constructor` has no producer any more, and constructor resolution by name sees only the first 🟡

Sema no longer builds `HirCallTarget::Constructor` (construction goes through an allocation
with the resolved `FunctionId` stamped), but the variant and its paths
(`ctor_fid_by_class`, `resolve_ctor_fid`, `CtorIndex::edge`) remain, and they resolve
**by name** — hence only the first constructor, which is wrong for a class that declares
several. `address_taken` and `thread_locality` now read the node's constructor;
`inherited_ctors` of `call_effects` searches by walking up the
chain. Remove the variant and these paths, or make them refuse a class
overloaded.

**Guard** : removing the variant breaks the compilation of every consumer.

**Where** : `crates/0-base/axle_hir/src/expr/call_target.rs` (the variant),
`crates/0-base/axle_hir/src/program/query/call_resolve.rs` (`resolve_ctor_fid` l. 42,
`ctor_fid_by_class` l. 64), `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs`
(`inherited_ctors` l. 120).

**Docs** : `docs/internal/sema/` (the shape of calls, `lowering/` pages).

**Proposal** : remove the variant `HirCallTarget::Constructor` and its paths
(`ctor_fid_by_class`, `resolve_ctor_fid`, `CtorIndex::edge`), or make a class
that declares several constructors be refused for as long as resolution by name remains.

**Proof** : the removal breaks the compilation of every consumer; the sample of a
class with several constructors must stay green.

**Size** : M.

**Depends on** : none.

### 287. `ctor_field_init::super_required` re-derives two facts of `ctor_check` 🟢

The set of constructors (`TypeIndices::constructors_of` against
`own_ctor_candidates` for the resolution of `super(…)`) and the arity
(`params.len() <= 1`, a hand-written `user_arity`).

**Guard** : expose `ctor_check::inherited_ctor_candidates` / `user_arity` and read them
here, or stamp "the base requires `super`" once.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_checks/ctor_field_init/rules.rs` (`super_required`,
l. 61, called at l. 31), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/ctor_check.rs`
(`inherited_ctor_candidates`, l. 205, **private** today).

**Docs** : `docs/internal/sema/checks/` (the constructor checks).

**Proposal** : expose `ctor_check::inherited_ctor_candidates` and `user_arity` (`pub(crate)`)
and read them in `super_required`; or stamp "the base requires
`super`" once, in the pass that knows it.

**Proof** : the existing constructor samples with `super(...)` stay green;
a missing required field stays rejected.

**Size** : S.

**Depends on** : none.

### 288. A `return` always goes through `lower_into_slot`, and only `bounded_reads` peels the `NullableWrap` 🟡

A nullable return gains a `Cast(NullableWrap)` root. `recognise.rs` peels
(`peel_nullable_wrap`); the other readers of the shape of the return
(`accessor_shape`, `tail_call`, the "returns a fresh value" stamps) have not been audited —
a stamp lost silently costs only performance.

**Guard** : a shared helper that peels once, read by each `sole_return` /
`body.result` matcher.

**Where** : `crates/0-base/axle_hir/src/expr/predicates.rs` (`peel_nullable_wrap`, l. 47);
the readers to audit: `accessor_shape`, `tail_call`, the "returns a
fresh value" stamps. `recognise.rs` is already a reader that peels.

**Docs** : `docs/internal/sema/analyses/lowering-stamps.md`.

**Proposal** : a shared helper that peels once, read by each `sole_return` /
`body.result` matcher.

**Proof** : a nullable return that loses its stamp must go red on a performance or IR
test; failing that, a unit test of the helper on `Cast(NullableWrap)`.

**Size** : S.

**Depends on** : none.

### 289. The uniqueness of a C symbol (E0778) is checked per crate, the doc says "per program" 🟢

The documentation of the pass now says "per crate" (`//!` of `native_symbol_collision.rs`):
the "say" half of the remedy is done. The substantive half remains: `reject_duplicate_native_symbols`
runs once per crate AST, with a fresh table, so two crates of a workspace that link the same
uncatalogued symbol are not compared. `declared_type_names`
(`lowering/per_crate.rs`) shows the collection over all the crates that would
need to be reproduced.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/native_symbol_collision.rs`
(`reject_duplicate_native_symbols`, l. 34), `crates/2-sema/axle_sema_lowering/src/lowering/per_crate.rs`.

**Docs** : `docs/internal/errors/codes/types-and-members.md` (E0778, "one C symbol, one binding").

**Proposal** : collect the uncatalogued symbols over all the crates, as `declared_type_names`
does, or restrict the doc of E0778 to the real scope.

**Proof** : a two-crate workspace that links the same uncatalogued symbol must produce E0778
(a multi-crate `compile_fail`); without the fix, it passes.

**Size** : S.

**Depends on** : none.

## §397 — Two independent derivations of "who can throw"

`hir_analyses::may_throw` and `axle_hir_facts::call::from_hir` + `cfg::unwind::carrier`
independently derive the same question ("does this node carry an unwind edge").
`call_graph.rs` acknowledges it ("mirrors the call-edge resolution
in `may_throw`"): an untyped mirror is a drift waiting to happen — porting an edge
would mean re-reading both; the entry of a `catch` arm of the ownership lattice already
reads `cfg::unwind`, so a divergence would also move the state a handler
starts from.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/may_throw.rs`, `crates/2-sema/axle_sema_passes/src/hir_analyses/shared/call_graph.rs`, `.../cfg/unwind.rs`.

**Repro** : `git grep -n "mirrors the call-edge" crates/2-sema` — the comment
of the mirror is its only guard.

**Guard** : carry the derivation into a single crate and read it from the other, or a
parity test that runs both over a corpus and refuses a divergence.

**Size** : M.

**Depends on** : none.

---

## §398 — `InstantiationKey::of` = `format!("{args:?}")`: a cache key built by Debug-format

The monomorphisation key of generic classes and functions is the `Debug` rendering of
the `Vec<HirType>`, allocated at each cache lookup. The contract "distinct ⇒ distinct" is
carried by a test rather than by the type: a custom `Debug` or a non-printed field of a
`HirType` variant would merge two instantiations into one (shared body, wrong `type_args`).
It belongs to the family of the round-trip through a string, on the cache
side.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/generics.rs` (`InstantiationKey::of`).

**Docs** : `docs/internal/sema/typing/traits-and-generics/generics.md`.

**Guard** : a newtype deriving `Eq`/`Hash` over a canonical structural form
(or a derived `HirType: Hash`) brings the key into the compiler — the test
`test_instantiation_key_*` stays as a transitional guard.

**Size** : S.

**Depends on** : none.

---

## §399 — The walker of the property lattice is a tree, not a CFG

The walker of `hir_checks/ownership/flow` walks statements as a tree.
Two holes were closed without changing the shape: the loop header is a
node of its cycle (test, body and latch iterated together, the `for` update at the
latch) and the entry of a `catch` arm is the meet of the states at the raising sites
of the `try`. These are two local fixpoints set in a tree walk: the
`break` stays a no-op that lets the walk continue past it, and nothing
links one site to another except recursion. The project already has `local_cfg` /
`cfg::descent`, which make exactly the tree → CFG bridge for the reclaim;
unifying the lattice on this bridge would replace the local fixpoints with a single
model.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/`, versus `crates/2-sema/axle_hir_facts/src/cfg/`.

**Docs** : `docs/internal/memory/ownership/flow-lattice.md`.

**What blocks** : the lattice carries facts per binding (not per place) and the
CFG of `axle_hir_facts` does not know the bindings — the port requires
bringing the bindings down into the CFG, which `local_cfg` does for its
own subset.

**Size** : L.

**Depends on** : none.

---

## §426 — `program.lambdas` is a dead table in prod, and seventeen consumers plus four doc pages hang facts on it

The builder hoists **every** lambda (capturing or not) into
`program.functions` via `LambdaFunction::hoist`; `push_lambda` is called only
by tests, so `program.lambdas` is therefore **always empty** in prod, and
`HirExprKind::Lambda` is never emitted (codegen: `LAMBDA_LEAKED_PAST_SEMA`).
Yet seventeen sema files walk the table (`return_widening`,
`dce`, `array_idioms`, `slot_class`, `bound_dispatch`, `field_len/scan`,
`hir_dump`, …), comments assert the false (« a body left on
`HirProgram.lambdas` would be skipped » — an impossible scenario), and four
`docs/internal` pages repeat the premise (`lsp/hover.md`, `lsp/lints.md`,
`sema/analyses/lowering-stamps.md`, `sema/analyses/lowering-stamps/bounds-and-length.md`).
Two doc intros carry the other face of the same premise (§432).

**Where** : `crates/0-base/axle_hir/src/program/doors.rs` (`push_lambda`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda.rs` (`LambdaFunction::hoist`), the 17 consumers (`git grep 'program.lambdas\|\.lambdas()' crates/2-sema`).

**Repro** : `program.lambdas.is_empty()` is true post-build, for any
program with a lambda.

**What blocks** : the danger is not the vestige, it is the unwritten carrying
invariant — « every lambda is hoisted into a non-native function, so covered
by the ~40 functions-only passes » exists nowhere as a contract. A
future non-hoisted lambda (async-lambda, capture by reference) would be
silently skipped by every functions-only analysis while the
seventeen walks of the table give false confidence.

**Guard** : remove the table and the variant (the clean kill); otherwise a
post-build invariant "`lambdas` empty" in `axle_hir::program::invariants`,
and the correction of the four doc pages in the same commit.

**Size** : M.

**Depends on** : §432 (the doc intros carried by the same premise).

---

## §449 — `loop_bounds_hoist` is declared `StampPass` « never adds » but rewrites `check` and retargets `call.target`

The row is built by `analysis!` with the empty invalidation set
(schedule contract: « only ever adds »). Yet `flip` writes
`i.check = BoundsCheckPolicy::Elided` and retargets `call.target` to the unguarded
twin, plus `mark_exact` on the index — a rewrite disguised as a stamp. The
`check` field is the fact stamped by `range`/`bounds_dom`/`bounds_redundancy`,
mutated well after without a declared `destroys`. No sema reader of `check` runs
after today, so no live miscompile — but the schedule's declaration lies, and any
future bounds pass moved after this one will read a `check` that the
contract says is frozen.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/groups.rs` (`flip`), `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` (the row).

**Guard** : declare the row with `destroys = FactSet::of(SemaFact::BoundsStamps)`
(or a dedicated fact). An internal test: « any row `analysis!` that writes a field
previously written by another row reddens ».

**Size** : S.

**Depends on** : §450 (the missing edges of the same row).

## §450 — Three missing `requires` edges in the schedule: the order depends on the declaration, not on the contract

- `loop_bounds_hoist` consumes `index_signedness` (`compute_nonneg_locals`
  bases its overflow proof on it) without a declared `requires` — the index is
  mandatory, a reordering would read an empty set without a single
  diagnostic.
- `array_count_check_downgrade` reads `nonneg_values` (published by `range`) with
  transitive `requires` only, through `nonneg_params`, which is
  *optional*.
- `short_trip` reads `loop_guard_ranges` (written by `range` and extended by
  `nonneg_params`), same transitive `requires`.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` (the three rows), `loops/loop_bounds_hoist/run.rs`, `memory/array_count_check_downgrade.rs`, `loops/short_trip.rs`.

**Guard** : declare `range` / `index_signedness` explicitly in the three
rows — a transitive edge through an optional row is not a contract.
No test changes for the current order.

**Size** : S.

**Depends on** : §449.

## §452 — `set_declared_array_uninit_ok`: two writers of the same fact in two phases with no edge between them

> **To reconfirm:** the two recognitions today bear on
> disjoint shapes (calloc vs literal declaration) — programmed drift, not
> observed.

The fact "this declared array needs no init" is written by
`calloc_elision` (pre-check) and by `unzeroed_alloc` (post-check), separated by
the whole Verify phase, with no `requires`/`forbids` edge — a monotone flag with no
retraction gate: if an intermediate transform introduced an array whose init
became necessary again, nothing turns red.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/calloc_elision.rs`, `unzeroed_alloc/mod.rs`, `crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs`.

**Guard** : a single gate with the protocol inside the gate, or a
`forbids` edge from one to the other.

**Size** : S.

**Depends on** : §453 (the second pair that would require the first `forbids`).

## §453 — `returns_fresh_alloc`: three writers in three phases, one of which erases, with no declared edge

> **To reconfirm:** the current positional order is correct — the mechanism
> is missing, not the behaviour.

The fact is written by `drop_insertion` (the proof), reset to
`conservative(false)` by `async_lowering` (the documented erasure), and imported
from the exports by `free_function` (build). Nothing in a schedule expresses
the erasure: it is the positional order of `clean_program` that carries the
contract. Reordering `lower_async` after the post-check would make
`thread_result_release` read a "fresh" proof on the machine body instead of the
natural body — and license a false `noalias`.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/async_lowering/mod.rs` (the erasure), `memory/drop_insertion`, `driver/free_function.rs`.

**Guard** : a `SemaFact::FreshAllocProof` destroyed by the async_lowering row —
the `destroys` mechanism already exists for transforms.

**Size** : S.

**Depends on** : §452.

---

## #glm — GLM audit (2026-11-01)

*The entries verified since (`§397`, `§398`, `§399`, `§426`) have joined
the body of the file and keep their `§`; the two pieces not
replayed remain here.*

### §400 — The memory correctness of collections lives in sema, with no safety net in their crate

The element acquisition, `releaseSlot`, the auto-free of buffers, the string acquisition
at the call site and the body-to-body analysis of FFI ownership live entirely in the
passes of `axle_sema`. The comment of `hashmap.axle` (`getOrDefault` → `__locate`)
states it bluntly: a simple style change — delegating to a helper — would introduce
a leak per call. The collections are correct as long as these analyses do not
regress, but nothing in their own crate checks it: five copies of the probe are
« required » by a comment.

**Where** : `crates/5-stdlib/axle_stdlib/axle/collections/`, versus `crates/2-sema/axle_sema_passes/src/hir_passes/memory/`.

**Docs** : `docs/internal/stdlib/collections.md`.

**Guard** : a watchdog of the shape of the collection bodies (the integration corpus
`ALLOC_BALANCED` over the five collections, run at each stdlib PR,
is the closest form that already exists); or the widening of the allocation
counter to runtime calls, which would make the leak visible to the counter
and not to reading.

**Size** : M.

**Depends on** : §42 (the two sides of the allocation counter do not cover
the same paths).

### §454 — The handover reads the `returns_owned_string` proof before it is complete

> **To reconfirm:** the window inversion is traced; the divergence of
> verdict depends on a `spawn f(s)` whose `f` is a non-native string producer.

`stamp_handovers` (pre-check) documents that `returns_owned_string` « has not
run yet » for the *result* expected of an `await`. But the same table also feeds
the `launched_hands_over` proof for the *arguments* of launches — at the
moment of the pre-check, it contains only the native shims. A `spawn f(s)` whose
`f` is a string producer proven later receives a degraded handover, then
`thread_result_release` (analyses) re-reads the full table: the two reads
of one same proof at two different windows can diverge on one same
`HirSpawn`. Both directions are documented leaks, never a release
of an alias — inconsistency of verdict, not of safety.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/entry.rs`, `crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs`.

**Guard** : a second pass of the handover after the step that completes the
string proof, or the proof carried on the node.

**Size** : M.

**Depends on** : §174 (the handover family).

### §455 — `EnumeratedCalls` declares the complete constructors that no walk lists

> **To reconfirm:** the contract is false for this class, but the only
> current consumer skips the "empty sites" case — the bug is latent, carried
> by the discipline of the consumer.

The filter of `EnumeratedCalls::build` excludes native/async/template/entry/value/
override/trait-slot — not the constructors, whose edges are listable
by no walk of the module (`HirCallTarget::Constructor` answers `None` to
`named_function`, and `super(args)` is a statement invisible to the collector). A
constructor answers `complete(ctor) == true` today. The next
consumer that treats zero sites as a vacuous proof will stamp a parameter
fact on a constructor fed by `super(0)`.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/shared/enumerated_calls.rs`.

**Guard** : make the filter exhaustive (exclude the constructors) or
document the contract; a test `!complete(ctor)`.

**Size** : S.

**Depends on** : §397 (the same family of walk mirrors).

### §456 — `sole_class_bodies`: an absent dispatch row counts as agreement on the single body

> **To reconfirm:** the proof gap is real, the impact nil as long as E0026
> aborts the compilation.

`SoleClassBodies::of` accepts the single body as soon as each descendant
satisfies `rows.get(…).is_none_or(…)` — the **absence** of a row counts as agreement.
An absent row has two causes of a different nature: the descendant
does not reach the trait, or `build_row` refused an incomplete row (E0026
already emitted). In the second case the static body is minted on the faith of a hole
in the table; the documented invariant "this table and the dispatch cannot disagree"
rests on a weaker reading than what the sentence promises.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/sole_class_bodies.rs`.

**Guard** : replace `is_none_or` with "the row exists and agrees"; no
test changes for sound programs.

**Size** : S.

**Depends on** : §268 (the neighbour of constructor resolution).

### §503 — `ArrayRepeat.uninit_ok` is a `bool` where `NewArray.data_init` is a `DataInit`

`T[N](v)` carries `uninit_ok : bool`; `new T[n]` carries `data_init : DataInit`. Both
say the same thing — may the buffer start unwritten? — with two types, two
names and two write gates (CONV-015: a semantic flag is an enumeration).
The reader who moves from one form to the other must know that `uninit_ok == true` is
`DataInit::Unzeroed`.

**Where** : `crates/0-base/axle_hir/src/expr/` (`ArrayRepeat`),
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/unzeroed_alloc/`,
`crates/3-codegen/axle_codegen_lower/src/aggregates/array/repeat.rs`.

**Guard** : replace the field with `data_init: DataInit` behind a `set_data_init`
(CONV-040); the field is serialised in the stdlib blob, so
`CURRENT_SCHEMA_VERSION` goes up and `METADATA_VERSIONS.md` receives its entry.

**Size** : M.

### §504 — `HirAllocStrategy` restates `DataInit` in libc vocabulary

`HugeCalloc` and `LibcCalloc` are the tiers of a zeroed buffer, `HugeAlloc` and
`LibcMalloc` those of an unwritten buffer: the tier repeats `data_init`, and codegen
reads both (`zeroes_on_allocation()` bridges them). Two facts for one
decision can diverge, and the names say the libc call (`calloc`, `malloc`) where
the reader of the language expects what the buffer contains (CONV-039).

**Where** : `crates/0-base/axle_hir/src/program/model/alloc_strategy.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/`,
`crates/3-codegen/axle_codegen_lower/src/mem/new_array.rs`.

**Guard** : keep in the strategy only the tier (`Libc`, `Huge`, …) and let
`data_init` choose the sub-call at the emission site; an IR test per tier and per
value of `data_init`.

**Size** : M.

## Audit `hir_builder` / `hir_codegen` (2026-11-11)

### §552 — `hash_key`, `cmp3`, `sort_key` and the coercion of `print` dispatch on the type in codegen 🟡

Four lowerers choose their emission by inspecting `args[0].ty`: more than a
hundred shape tests on `HirType` between the four of them. Their headers accept it — the
choice is made there so that monomorphisation has nothing to rewrite. It is a shape
decision taken by codegen (CONV-001): a type without a strategy comes out as an internal
error without a user `Span`, no HIR pass can specialise or fold these calls, and the table
"which type hashes how" is split across three files.

**Repro** : `grep -c "HirType::" crates/3-codegen/axle_codegen_lower/src/builtins/{hash,cmp3,sortkey}.rs crates/3-codegen/axle_codegen_lower/src/builtins/print/coerce.rs`.

**Where** : `crates/3-codegen/axle_codegen_lower/src/builtins/hash.rs`, `crates/3-codegen/axle_codegen_lower/src/builtins/cmp3.rs`,
`crates/3-codegen/axle_codegen_lower/src/builtins/sortkey.rs`, `crates/3-codegen/axle_codegen_lower/src/builtins/print/coerce.rs`.

**Leads** : a sema pass placed after monomorphisation stamps the strategy on the
call node; codegen transcribes it. The argument "monomorphisation stays blind"
still holds, since the pass runs after it.

**Guard** : `opt_floor_equivalence` and the IR floors unchanged; a `compile_fail`
for a type without a strategy, today an internal error.

**Detail** : [`ARCHITECTURE_SEMA_CODEGEN_BOUNDARY_2026-11-11.md`](../audit/architecture/ARCHITECTURE_SEMA_CODEGEN_BOUNDARY_2026-11-11.md).

**Size** : L.

### §553 — Two codegen readers keep in production a fallback that only the test fixtures reach 🟢

`signature_return_type` recomputes the promoted return type when `effective_return_type`
is `Unit` and the declared type is not. `read::class::site_constructor` answers
for an allocation site without a stamped constructor by the rule that the stamp transcribes (the
only constructor of the class, otherwise that of the nearest ancestor). Both cases
exist only for a HIR built by hand: sema stamps both facts on every
analysed program. Neither of the two fallbacks diverges, but each masks a forgotten stamp
instead of reporting it.

**Where** : `crates/3-codegen/axle_codegen_lower/src/functions/return_policy.rs` (`signature_return_type`),
`crates/3-codegen/axle_codegen_lower/src/read/class/registry.rs` (`site_constructor`).

**Measure** : the two fallbacks disabled, the corpus compiled and run passes whole,
and 188 unit tests of `axle_codegen` fail, all on the same LLVM verification error (a `ret`
of a value in a function declared `void`): these are the fixtures that set `return_type`
without `effective_return_type`. No failure was attributed to the constructor fallback,
which the first may perhaps mask.

**Leads** : the fixtures go through a test constructor that applies `main_signature`
and `site_constructor::run`; the two readers become bare reads, and a site
without a stamp whose chain declares a constructor becomes an internal error.

**Guard** : the tests of `functions/` and `alloc/` green without the fallbacks.

**Size** : M (the number of fixtures to route through the test constructor).

### §555 — Twenty-two `mod.rs` carry logic, and four inline test modules remain to be moved out 🟢

CONV-019 wants a wiring `mod.rs`. In `hir_builder` and `hir_codegen`, twenty-two
exceed 120 production lines, up to 380 (`hir_builder/expr/mod.rs`, which is the
dispatch of every expression).

The giant test modules have been moved out into sibling files, except four whose body
contains a fixture in column zero (a multi-line string), which a mechanical move
could alter: `crates/3-codegen/axle_codegen_lower/src/optimization/attrs/runtime_attrs/plan.rs`,
`crates/3-codegen/axle_codegen_lower/src/expr/casts.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/string_concat.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default.rs`.
The fixture factories (`sp`, `int`, `lit`) remain rewritten in each test
module.

**Repro** : `wc -l` over the `mod.rs` files of the two folders, stopping at the first
`#[cfg(test)]`; the two tables of the record give the reading.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/`, `crates/3-codegen/axle_codegen_lower/src/`.

**Leads** : the content of a `mod.rs` moves down into a named file; the four
remaining modules are moved by hand, checking their fixtures; one `test_support` per crate
carries the factories.

**Guard** : an `axle_internal_lint` rule on the production size of a `mod.rs`,
with its refused fixture.

**Detail** : [`ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md`](../audit/architecture/ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md),
that also carries the split of the folders that are too broad.

**Size** : L, splittable file by file.

### §556 — Monomorphisation recovers the class and method of a symbol by splitting it, and the synthesised names are written inline 🟡

`method_clone.rs` recovers the class and the method of a stdlib symbol by splitting it
(`strip_prefix`, then `find("_Class_")`), and renames a user symbol by
replacing a prefix. The split lies as soon as one class name contains another one
preceded by an underscore. Moreover the names that lowering manufactures
(`safe$recv$…`, `…$mono…`, `…::Entry`) and the method name `concat` are literals
at the site of use (CONV-005, CONV-044).

**Repro** : `grep -n 'fn rebrand_user_class_symbol\|fn parse_stdlib_method_symbol' crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/method_clone.rs`.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/method_clone.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method/safe_nav.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/free_fn.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method.rs`.

**Leads** : a symbol is built from its parts (module, class, method) kept on the function,
it is not re-parsed; the synthesised names go through named factories in a module,
as `labels/` does on the codegen side.

**Guard** : a test that instantiates two generic classes one of whose names contains the other.

**Size** : M.

### §557 — The HIR abbreviates the AST's names, and its nodes carry thirty-three `bool` flags 🟢

`AddressOf` becomes `AddrOf`, `Assignment` `Assign`, `CompoundAssignment` `Compound`,
`Unshare` `TryUnwrapShared`; the family of releases mixes `Free`, `Drop` and
`Destroy` in two word orders (CONV-039). Ten expression or statement payloads and twenty-three
fields of `HirFunction` / `HirLocal` / `HirParameter` are
`bool` (CONV-015), which `§503` already notes for a single one of them.

**Where** : `crates/0-base/axle_ast/src/`, `crates/0-base/axle_hir/src/expr/`,
`crates/0-base/axle_hir/src/stmt/`.

**Leads** : the correspondence table of the record, one rename per commit; each
`bool` becomes a two-variant enumeration behind its `set_*`.

**Guard** : `axle_doccheck` (the names cited) and the exhaustive dispatchers.

**Detail** : [`ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md`](../audit/architecture/ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md).

**Size** : L.

### §558 — `fuse_entries` rewrites accesses by a walk with `_ =>` arms 🟡

The key/value → entries fusion recognises `Local`, `Field`, `Index` and `Assign(Index)`
and lets through any other form (ten `_ =>` arms). A new form of access to one of
the two fused arrays would not be rewritten and would break nothing at compilation
(CONV-003).

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/fuse_entries/rewrite.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs`.

**Leads** : the walk names the variants it ignores, or `verify.rs` refuses the fusion
as soon as one of the two arrays appears in a form that the rewrite does not know.

**Guard** : a sema test on a fused class one of whose methods reads the length
of one of the two fused arrays.

**Size** : S.

### §559 — The store of an address into an integer field of an async frame is reconciled from the LLVM shape 🟢

`reconcile_store_shape` looks at the LLVM type of the value and that of the slot: a pointer
written into an integer slot becomes a `ptrtoint`, a pointer written into an inline array is
refused. The first case is that of a coroutine frame field declared at an integer
width and which holds an address: it is a shape that the async lowering knows
and that nothing states in the HIR. (The `T | null` boundaries that were decided the
same way no longer are: sema puts the `NullableWrap`, codegen reads the HIR type.)

**Where** : `crates/3-codegen/axle_codegen_lower/src/assignment/store_shape.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/async_lowering/`.

**Leads** : the async lowering types the field as an address, or puts an explicit cast
on the value it stores there; `reconcile_store_shape` keeps only the refusal.

**Guard** : the coroutine corpus; an internal error if a value arrives without the
shape of the slot.

**Size** : S.

### §563 — The conditionals that sema passes manufacture have arms of different widths, reconciled at emission 🟢

A `let`, a store, a struct literal field, an argument, a `return` and the arms
of an `if` expression or a `match` written in the source carry their numeric widening
as a `Cast` placed by sema. There remain the conditionals that passes build
themselves: the `get(i) ?? d` opened by `accessor_coalesce`, the guard of
`?.`, the async normalisation, the guard of a prefetch, the Mersenne fallback. Their two
arms do not always have the width of the node, and `coerce_numeric` brings them there at emission
from the two HIR types. Removing this reconciliation makes the corpus fail on
« diamond branches produced mismatched LLVM types ».

**Repro** : remove the call to `coerce_numeric` in `lower_arm` and run the corpus.

**Where** : `crates/3-codegen/axle_codegen_lower/src/expr/control.rs` (`lower_arm`),
`crates/3-codegen/axle_codegen_lower/src/expr/match_expr.rs` (`store_arm_result`); the producers:
`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/accessor_coalesce/`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method/safe_nav.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/async_lowering/normalize.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/loops/gather_prefetch/mod.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/numeric/mersenne_modulo/fold.rs`.

**Leads** : a single gate for constructing a conditional in `axle_hir`, which
takes the type of the node and places the cast on each arm; each producer goes through it.

**Guard** : the corpus and the IR floors; an internal error if two arms arrive at
different widths.

**Size** : M.

### §564 — Diagnostics still show `Point*`, `&T` and `arena<T>`, and the completion `[T; n]` 🟢

`pretty_type` renders `HeapOwned<T>` as `T*`, a borrow as `&T` and an arena reference as
`arena<T>`: three forms that are not written in Axle, where a class is named without a star
and where the tier does not appear in the type. The LSP completion, for its part, renders an
array as `[T; n]` and `[T]`, Rust's syntax, when the language writes `T[n]` and `T[]`.
(The nullable, for its part, now displays as `T | null`.)

**Repro** : `let p : Point = 3;` → the message cites `Point*`.

**Where** : `crates/0-base/axle_hir/src/pretty/mod.rs` (`pretty_with`),
`crates/6-tools/axle_lsp/src/completion/type_ref.rs` (`format_type_ref`).

**Leads** : decide what a diagnostic must show of the tier (nothing, or a separate note),
then render the source form; align the completion on `pretty_type`.

**Guard** : the tests of `pretty` and those of the completion.

**Size** : S.

### §617 — The teardown of an enum class payload classifies its array elements in codegen 🟡

`stmt/drop_enum.rs::emit_dyn_array_free` calls `ArrayElementCleanup::classify_with_facts` with
the evidence `ElementOwnership::owns_objects()`: it is codegen that decides how the elements
of an array carried by a variant are freed, and under which proof of ownership. The three other
readers of this classifier are in sema (`drop_insertion`, `synth_destructors`), which stamp `HirStmtKind::FreeArray { element_cleanup }`;
here the decision is taken at emission time, out of
reach of any sema analysis (termination, effects, reachability of the called destructor).

**Repro** : `enum Bag { Empty, Of(Item[]) }` with a class `Item` that has a destructor;
the HIR's `DropEnumPayload` names no element form, yet the IR contains the walk
`dtor_then_free`.

**Leads** : carry the form per variant and per field on `HirStmtKind::DropEnumPayload` (or on
the enum definition), stamped by `drop_insertion` where it emits the statement; codegen reads.
Serialised field: bump `CURRENT_SCHEMA_VERSION` and a `METADATA_VERSIONS.md` entry.

**Guard** : an `axle_sema` test that reads the form on the statement, and the rule
`hir-fact-call-in-codegen` extended to `classify_with_facts`.

**Where** : `crates/3-codegen/axle_codegen_lower/src/stmt/drop_enum.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/emit_dec.rs`.

**Size** : M.

### §619 — The entry identity and the promotion of `main`'s return are recomputed by codegen 🟡

The program's entry is recognised by `name == "main"` at about six places in codegen, and the
promoted return type of `main` is recomposed from three fields (`return_type`,
`effective_return_type`, the entry identity) at two places that can diverge:
the signature is declared `i32` from the recomputed promotion, while the body reads only
the stamp. The SIMD initialisation flags and the exception-class registration flags are set
at AST construction and read as they are by `emit_body`.

**Repro** : an `HirFunction { name: "main", return_type: Unit, effective_return_type: Unit }` with an
empty body is declared `i32` and its body ends with `unreachable`, without `ret i32 0`
(`functions/tests.rs::test_void_main_fixture_falling_off_the_end_returns_zero`).

**Where** : `crates/3-codegen/axle_codegen_lower/src/functions/return_policy.rs:23-35,62-64`,
`functions/declare.rs:72,300`, `functions/emit_body.rs:96-122`, `exit/clean.rs:105-194`,
`crates/0-base/axle_hir/src/program/model/function_methods.rs:362`.

**Leads** : `HirFunction::is_entry` and `HirFunction::entry_return_promoted`, written by the signature
pass of `main`, read by `read/`; the two flags moved into a HIR analysis. Serialised
fields: bump of `CURRENT_SCHEMA_VERSION` and a `METADATA_VERSIONS.md` entry.

**Guard** : the test above, and an `axle_internal_lint` rule that refuses `== "main"` in
`axle_codegen`.

**Size** : M.

### §620 — The choice of `udiv`/`sdiv` and the `INT_MIN / -1` clause are derived from ranges by codegen 🟡

`ops/div_guard.rs` chooses the instruction family (`udiv` if both ranges are non-negative) and
decides whether the overflow clause is live, from the ranges, whereas `DivGuard::needs_overflow_guard()`
exists in `axle_hir` and is never called. Codegen redoes
the same work for a constant (`const_div.rs`: power of two, `0`, `±1`, with its own
`INT_MIN` table that duplicates `HirType::int_min_u64`), for eligibility for the `magic`
path (`magic_div.rs`: type `i64`, signedness recomputed, constant operand), and the
division of a vector ignores `DivFacts` to always emit the full guard. The compound division
`x /= n` has no guard stamp (`HirCompoundExpr` carries none): full guard, even when
sema proved the divisor positive, and it is not routed through `magic_div::try_lower`, so a
loop-invariant divisor gets no multiply on the assignment form.

**Where** : `crates/3-codegen/axle_codegen_lower/src/ops/div_guard.rs:92-117,144,148`,
`ops/const_div.rs:60-263`, `ops/magic_div.rs:97-103`, `ops/arith.rs:255-265`,
`assignment/assign.rs:193-194,255-258`.

**Leads** : `DivFacts` carries the signedness of the instruction, the overflow clause and the
strategy (`ShiftUnsigned{k}`, `ShiftSigned{k}`, `Magic`, `Guarded`); `HirCompoundExpr` carries
`signedness` and `div_guard`; codegen reads.

**Guard** : the 23 tests of `ops/tests.rs` (predicates and guards read in the IR), and an `axle_sema`
test that reads the strategy on the node.

**Size** : L.

### §621 — The atomicity of a reference count without a `Refcount*` node is recomputed by codegen 🟡

For the sites that have no `RefcountInc`/`RefcountDec` node (closure capture, teardown of its environment,
the transition `own ↔ Shared`), codegen derives the atomicity from `thread_local_shared_classes`.
Atomicity is the fact that separates a `Shared<T>` counted without atomics from
one counted with them: two computations that diverge, and two threads free the same object.

**Where** : `crates/3-codegen/axle_codegen_lower/src/closures/create.rs:63`,
`closures/drop_env.rs:73`, `alloc/transitions.rs:95`, `read/memory.rs:16-21`,
`expr/signedness.rs:184-189`.

**Leads** : `Capture::atomicity`, `OwnedEnvField::atomicity` and `HirTryUnwrap::atomicity`, written
by `hir_analyses::memory::thread_locality`; codegen reads.

**Guard** : the 24 tests of `thread_locality`, and
`concurrency/shared_behind_a_launched_trait_is_counted_atomically.axle`.

**Size** : M.

### §622 — Widths, extensions and `nsw`/`nuw` claims are composed at emission 🟡

`HirBitBinary` has no `unified_ty` (`HirArithBinary` and `HirCmpBinary` have one): codegen reconciles
the widths of `& | ^` and of the shifts from the LLVM widths. The `nsw`/`nuw` claim
of a `for … of` induction is composed in `latch.rs` from the shape of the bound, the
signedness of the counter and that of the range. The arms of a ternary and the arithmetic
operands of different widths are coerced without a `Cast` node (sema accepts the narrower
arm). An `i1` forces `zext` whatever the stamped signedness, whereas `Bool` carries `Signed`.
The range of a loaded `bool` or `char` is set from the shape of the type.

**Where** : `crates/3-codegen/axle_codegen_lower/src/ops/mod.rs:58-66,137-185`,
`loops/range/latch.rs:90-139`, `loops/range/lower.rs:98`, `expr/control.rs:113-145`,
`ops/arith.rs:57-58`, `expr/int_width.rs:38-43`,
`optimization/metadata/range_md.rs:117-119`.

**Leads** : `unified_ty` on `HirBitBinary` (promotion pass); `HirForOfStmt::induction_wrap`
(loop-shape pass); explicit `Cast` nodes; an extension stamp for a coercion
from a boolean; the range of a `bool`/`char` in a single table of `read/`.

**Guard** : `ops/tests.rs` and `loops/tests.rs`, which read the predicates and the flags in the IR.

**Size** : M.

### §623 — Codegen again decides the allocation strategy, the constructor, the release and the layout of an environment 🟡

`AllocSite::new` discards `HirAllocation::strategy` (including `StdlibFfiHandle`), and `alloc/heap.rs`
re-decides by `is_stdlib_handle(ty)`. When `ctor_fid` is `None`, `read/class/registry.rs`
goes up to the constructor of the nearest ancestor. The release of a `Free` or a `FreeArray`
is chosen from the static type of the operand (header, element, stack), and its size
is reread from the header in statistics profile. Three sources state the layout of a closure
environment (`HirClosure::captures[*].ty`, `closure_env.field_tys`, `DropClosureEnv.field_tys`).
A signature that "carries the failure path" is recomposed from ten HIR fields, and the number
of LLVM tail slots is recalculated at `bind_params` although `declare` already fixes it.

**Where** : `crates/3-codegen/axle_codegen_lower/src/alloc/heap.rs:51,237-239`,
`alloc/site.rs:34-43`, `alloc/free.rs:45`, `alloc/array_free.rs:154-196,264-266`,
`closures/create.rs:30-31`, `closures/capture.rs:44-45`, `closures/drop_env.rs:60`,
`read/function.rs:39-56`, `functions/bind_params.rs:36-39`.

**Leads** : read `site.strategy`; `HirAllocation::ctor_fid` always resolved by sema;
`HirStmtKind::Free { has_header }` and a release size carried as `DropArray` does;
a single environment layout, read everywhere; `HirFunction::failure_transport` and
a signature-layout structure shared by `declare` and `bind_params`.

**Guard** : the 24 tests of `alloc/shape_tests.rs` and the 7 of `closures/tests.rs`, plus an `axle_sema`
test per stamp.

**Size** : L.

### §624 — Codegen derives the shape of a GEP, of a `catch` clause, of an enum tag and of a length from the shape of a type or a value 🟡

`mem/index/gep.rs` recognises a `Local` to derive from it the buffer length of a vector
builtin, forces `Elided` and the default signedness for any builtin, and chooses the GEP shape (`[N x T]`
inline or flat) twice, from the type and then from `len_source`. `mem/index/length.rs`
falls back to a header read when `HirLenSource::Unknown`. `aggregates/enum_tag.rs`
decides "this operand is an enum" from the shape of the LLVM value, and `enum_ctor.rs`
rereads the width of the tag from the mapped struct instead of the declared backing.
`exceptions/dispatch.rs` computes the classes accepted by a `catch` clause by walking the type.

**Where** : `crates/3-codegen/axle_codegen_lower/src/mem/index/gep.rs:64-98,301-328`,
`mem/index/length.rs:51-99`, `aggregates/enum_tag.rs:19-20`, `aggregates/enum_ctor.rs:50-58`,
`exceptions/dispatch.rs:147-159`.

**Leads** : `HirVectorBuiltinCall.len_source` and a stamped bounds policy; `HirIndexExpr.gep_shape`
written by `len_source`; sema stamps `Header` or `Const` on every synthesised
node, and `Unknown` becomes an internal error; an enum/integer marker on the comparison;
`tag_bits` on `EnumCtor`; `HirCatchClause.accepted_class_ids`; the element ceiling that LLVM carries
in `axle_common::limits`.

**Guard** : the tests of `mem/tests.rs`, `aggregates/tests.rs`, `exceptions/tests.rs`.

**Size** : L.

### §625 — Codegen unit partitioning derives from the program's shape what sema knows 🟢

`reach_is_stamped` concludes "sema has pruned the unreached bodies" because a function is `Unreached`;
`is_replicated` recomposes `inline_hint == Always && !c_export && !entry`;
`emits_a_body` rereads `is_native`, `is_template_body` and `reach`. The fact that a module
calls a vector-maths kernel is read from the symbols of the LLVM module instead of
from what the vector-builtin lowering emitted.

**Where** : `crates/3-codegen/axle_codegen_lower/src/units.rs:231,244,255`,
`compiler/vector_kernels.rs:129,136`.

**Leads** : a program flag `reach_pruned` written by the `reach` analysis; a per-function placement
(`Owned`/`Replicated`) written by the inlining analysis; the set of named kernels,
stamped by the vector-builtin lowering.

**Guard** : the tests of `units.rs` (plan, determinism, replication, bounds), and a sema test
per stamp.

**Size** : M.

### §626 — The LLVM kernel decides policies that its caller should decide, and names the language 🟡

The kernel is meant to be language-agnostic (R-09) and to decide nothing that is a policy. Yet
it fixes: `MAX_CLAIMABLE_ALIGN = 16` and a `cap_alignment` silently applied to every access,
the recipe of a `malloc` allocator (`allocator_plan`), the `LocalExec` TLS model for a "whole
binary" scope (safe for an executable only), the base CPU and `DEFAULT_RELOC`, the hard-coded
registration of the x86 and aarch64 targets, the `Warning` merge behaviour of all module flags,
one thread per output without a ceiling, "a null pointer is fatal" in `emit_checked_alloc`,
the removal of `target-cpu` on import, the `Internal` linkage of every synthesised
function, and the silent renaming of a duplicated symbol by `declare_function`. The ABI convention
of an `i64` slot (`abi64`), the order of a wide pointer and the tag-first layout are
also there. Four language literals (`"axle.probe"`, `"axle.md.identity"`, `"Axle"`) live
in `metadata/`. The catalogue of effects of runtime symbols (`runtime_attrs/plan.rs`)
duplicates `axle_common::abi::runtime_fn` (CONV-005).

**Where** : `crates/3-codegen/axle_codegen_llvm_kernel/src/annotate/attributes/align.rs:22`, `memory.rs:55-84`,
`attr_plan.rs:205-247`, `globals.rs:67-74`, `target.rs:94-101,304-342,361-370`,
`ir_module.rs:124-134,264`, `units.rs:59-70`, `alloc.rs:87-92`, `link.rs:261-287`,
`synth_fn.rs:81`, `builder/operators/abi64.rs`, `builder/types/fat_ptr.rs`, `builder/types/tagged.rs`,
`builtins.rs:118`, `metadata/{mod,distinct,rewrite}.rs`,
`crates/3-codegen/axle_codegen_lower/src/optimization/attrs/runtime_attrs/plan.rs:123,135`.

**Leads** : each becomes a parameter (a target, an output type, an `OnNull`, a metadata
kind name); a runtime symbol's effects go on the `runtime_fn` line; `#[must_use]`
on the verdict.

**Guard** : the kernel's tests (`src/tests/`), and an `axle_internal_lint` rule that refuses
a language literal in `axle_codegen_llvm_kernel`.

**Size** : L.

### §627 — `validate_references` looks at no call target and no expression `LocalId` 🟠

`HirProgram::validate_references` only looks at the methods of classes and exceptions. No call
target (`HirCallTarget`), no expression `LocalId`, `ParamId` or `HirNodeId` is bounded by its
table. The walk of `assert_well_formed` (`program/invariants.rs`) already covers expression
and statement placeholders; that is where these bounds should be added.

**Repro** : build by hand an `HirProgram` where an expression reads `LocalId(99)` in a body that does
not have that local; `validate_references()` does not panic.

**Where** : `crates/0-base/axle_hir/src/program/invariants.rs` (`validate_references`), called by
`pipeline/program_run.rs` (`assert_invariants`).

**Leads** : extend the `HirVisit` walk of `assert_well_formed` (or a neighbouring visitor) to bound these
identifiers; a typed refusal rather than an `assert!`, since the door serves production.

**Guard** : an `axle_hir` test that builds an identifier outside the table and must go red without the bound; the
`compile_pass` corpus stays green (a false positive there would be a real hole in sema).

**Size** : S to M.

### §628 — The program's fingerprint does not read the content of strings, and allocates a `String` per table entry 🟡

`fingerprint::hash_side_tables` hashes `strings.len()`: a pass that would rewrite the bytes of
an already-interned string without adding one would appear to have changed nothing,
whereas `HirProgram::strings` is a `pub` field. Today no pass writes into an existing
entry (only the interning door `push`), so the gap is latent. Moreover `unordered` builds a
`Vec<String>` of the `Debug` representation of each element before sorting it: the cost follows
the size of the tables at each fingerprint taken. This cost is not measured.

**Where** : `crates/0-base/axle_hir/src/program/fingerprint.rs` (`hash_side_tables`, `unordered`),
`crates/0-base/axle_hir/src/program/hir_program.rs:63`.

**Leads** : hash the content of the strings (the pool is small), or close the field behind
the interning door and keep the count; measure the fingerprint on a large program before
specialising `unordered`.

**Guard** : a `fingerprint` test that rewrites an entry of `strings` keeping the count, and must
move the fingerprint.

**Size** : S (string content); M (collections, after measurement).

### §629 — The `inbounds` proof is tied to the index, not to the allocation 🟠

`InBounds` carries the index and the origin (`ProofOrigin`), but neither the base nor the extent: a token
minted by `guard_index(idx, len_a, …)` is accepted by `element_addr(shape, buffer_b, idx, …)` as soon
as `idx` is the same `Int`, whereas `buffer_b` may be shorter than `len_a`. `guard_condition` takes
`about` and `bad` separately without showing that `bad` bears on `about`; `assume_static` is the caller's
word; and `WordSpan` keeps the same proof without tying it to the base of `load_word`
/ `store_word`. Tying the proof to the SSA value of the base would refuse correct code (the base
is reloaded between the guard and the GEP): what is needed is an allocation identity that sema stamps
and the kernel compares.

**Repro** : two buffers of different sizes, a guard against the length of the larger one, and
`element_addr` on the smaller with the same index: the `inbounds` GEP is emitted.

**Where** : `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/guards/bounds.rs` (`InBounds`, `guard_condition`),
`builder/mem/gep.rs` (`element_addr`), `builder/mem/word.rs` (`WordSpan`).

**Leads** : an allocation identity (`HirLenSource` on the sema side, an opaque token on the kernel
side) carried by the guard and by `element_addr`, which refuses a mismatch; `Asserted` refused where
a guard is possible; the sites that assert today (`concat`, `fill`, `array_free`, `join_narrow`,
`gep.rs` Elided/Waived, the preserved prefix of `new_array/grow.rs`, the word span of `builder/mem/word.rs`) first move to a named identity.

**Guard** : a kernel test that builds the repro and must go red without the comparison; an `axle_internal_lint`
rule that refuses `assume_static` outside the listed sites.

**Size** : L.

### §630 — The constant doors `splat`, `const_lanes` and `const_fields` refuse neither width nor arity 🟡

`VectorRepr::splat(lane)` and `VectorRepr::const_lanes(lanes)` pass their operands to `const_vector`
without comparing the width of each lane to the element of the vector; `const_lanes`
checks the number of lanes, not their type. `StructRepr::const_fields(fields)` passes its own to
`const_named_struct` without checking either the number of fields or their type. The neighbouring
doors (`const_exact`, `Types::const_array`, `Types::vector`) refuse through a returned
value; these ones build a malformed constant, or make an LLVM assertion fail.

**Repro** : `vector(i64, 4).splat(<i32 constant>)` ; `struct_of([i64]).const_fields(&[])`.

**Where** : `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/types/repr_kinds.rs` (`splat`, `const_lanes`,
`const_fields`).

**Leads** : the same check as `const_array_of` (a constant of the element's exact type), written
once and read by the three doors; the return becomes `Option` or `IrResult`, and the
callers of `splat` and `const_fields` read the verdict.

**Guard** : a test per door in the kernel's `repr_and_values` suite (file `minted_constants.rs`),
which must go red without the check. None is written yet: without the refusal,
the case aborts the test process.

**Size** : S.

### §631 — `store_word` does not know the width of the word, and `ByteSwap` does not carry its own 🟡

`load_word` receives the width of the word; `store_word` does not receive it and writes the value
it is given, whatever its width, at the address covered by the `WordSpan`. A guard taken for
a 16-bit word therefore allows a 64-bit write. `ByteSwap` wraps a bare `Function`: a swap
declared for 64 bits and used on a 32-bit word is refused only late, by the argument check of
the call. The link between the proof and the base is the subject of §629; here it is the link
between the proof and the width.

**Repro** : `word_out_of_range(idx, len, W16, …)`, then `store_word(base, span, <i64 value>, …)`: the
`store i64` is emitted.

**Where** : `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/mem/word.rs` (`WordSpan`, `store_word`,
`ByteSwap`, `swapped`).

**Leads** : `WordSpan` and `ByteSwap` carry their `WordWidth`; `load_word` and `store_word`
refuse a value, a swap or a requested width that is not the span's.

**Guard** : two tests in the kernel's `repr_and_values` suite (file `word_access.rs`): value
too wide, swap of another width; both red without the refusal.

**Size** : S.

### §632 — The strategy of a comparison is chosen by codegen from the shape of the types and of the lowered value 🟡

`ops/cmp.rs` chooses among five paths (tagged nullable, `string | null`, strings, pair of
pointers, scalars) by reading the shape of `lhs.ty`, `rhs.ty` and `unified_ty`, then by asking
the **LLVM value** whether it is a pointer (`as_pointer()`). The choice therefore depends
on how an operand was lowered, not on a fact that sema wrote. `cmp/nullable.rs` recognises
the `null` literal at the same index: a `null` typed `Nullable<i32>` placed on the
left is taken for the tagged operand and ends as an internal error (`cmp_pointers rhs must be int-like`).
Sema types this literal `Nullable<Unit>`, so no real program reaches it today;
only a HIR built by hand shows it.

**Repro** : a `HirCmpBinary` whose `lhs` is a `NullLiteral` typed `Nullable(I32)` and whose `rhs` is
a parameter `Nullable(I32)`.

**Where** : `crates/3-codegen/axle_codegen_lower/src/ops/cmp.rs` (`cmp`),
`ops/cmp/nullable.rs` (`cmp_nullable`), `ops/cmp/strings.rs` (`cmp_string_nullable`).

**Leads** : a `strategy` field on `HirCmpBinary`, written by the pass that already writes
`unified_ty` and `signedness` (`TaggedNullable`, `NullTest`, `StringContent`, `Identity`, `Scalar`);
codegen reads and no longer looks at the value.

**Guard** : the comparison tests of `ops/tests.rs` (predicates read in the IR), and an `axle_sema`
test that reads the strategy on the node.

**Size** : M.

### §633 — The class hierarchy and the archive lookup are each derived twice 🟢

Three small duplications, with no known fault today. `read/class/hierarchy.rs` filters
`HirTypeDef::Exception` for `exception_registrations` and re-walks the whole type table
at each `has_subclass`, whereas sema already stamps the descendants of a class (not those of
an exception). `read/program.rs` takes bare `u32`s in `interned_string` and `global_const`
(CONV-016). `crates/3-codegen/axle_link/src/lib_lookup.rs` writes twice the layout of the folders around
the executable (`find_axle_lib` and `search_directories`) and reads the process environment
in place, which forces its tests to modify global variables under a lock.

**Repro** : no symptom; adding a search folder requires two edits that must
stay in agreement.

**Where** : `crates/3-codegen/axle_codegen_lower/src/read/class/hierarchy.rs`,
`crates/3-codegen/axle_codegen_lower/src/read/program.rs`,
`crates/3-codegen/axle_link/src/lib_lookup.rs`.

**Leads** : a stamp "has a subclass" that also covers exceptions, read by codegen;
`StringId` and `GlobalId` in both signatures; a single list of folders, built
from a snapshot of the environment that the tests build.

**Guard** : the neighbouring tests of the three files (`hierarchy_tests.rs`, `program_tests.rs`,
`lib_lookup_tests.rs`).

**Size** : S.

### §635 — Tearing down a `T[N]` of structs emits one instruction per slot, with no ceiling 🟡

`inline_elements_teardown` builds a block of `count` `StackDtor` instructions, one per slot of
the array, each addressed by an `Index` with a constant index marked `BoundsCheckPolicy::Checked`.
Nothing bounds `count`: a local `Buf[4096]` whose struct holds a buffer gives 4096
unrolled destructor calls and as many bounds checks on an index the type already proves.

**Repro** : `struct Buf { data : i32[] }` then `let bufs : Buf[4096] = …;` in a function;
read the number of destructor calls in `--emit=llvm-raw`.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/inline_elements.rs`.

**Leads** : beyond a threshold named in `axle_common::limits`, a loop counted over the slots; `BoundsCheckPolicy::Elided`
for an index that is below the size by construction.

**Guard** : an IR test that counts the destructor calls for a large `N`, and the `alloc_balanced`
sweep.

**Size** : S.

### §638 — The vector kernels `sinf` / `cosf` are proposed without looking at the target's architecture 🟠

`Compiler::vector_kernels` answers `Folded` as soon as the optimiser runs, the target is the host,
and a leaf is registered. The body of the kernels (`simd_dispatch/vmath.rs`) exists only under
`#![cfg(target_arch = "x86_64")]`, and the `VectorMath` table knows only four `f32` lanes. On a
host of another architecture, if the leaf is registered without a body, a call would name a kernel
that nothing defines. Reading finding: to be confirmed on an AArch64 host, where the generated
leaf may also be empty and the symbol never declared.

**Repro** : on an AArch64 host, a loop `@float(fast)` over `x.sin()` in `f32` at `-O2`; read whether
`__axle_simd_sin_f32x4` appears in the IR and whether the link succeeds.

**Where** : `crates/3-codegen/axle_codegen/src/compiler/vector_kernels.rs`,
`crates/4-runtime/axle_runtime/src/simd_dispatch/vmath.rs`,
`crates/0-base/axle_hir/src/tables/vector_math.rs`.

**Leads** : `VectorMath::lane_counts` takes the architecture of the target and answers empty outside
x86-64; or the `vector_kernels` door reads the presence of a body in the leaf.

**Guard** : a `vector_kernels` test on an AArch64 target that expects `Absent`.

**Size** : S.

### §639 — `copy` of a string silently shares the source when the cloning builtin is missing 🟢

`CopySource::detached_string` calls the builtin `__string_clone`; when `builtins::id_for` does
not find it, it yields a read of the source string. The copy then names the same string
as the original, with no diagnostic. The destructor frees a `string` field only if each write
there places an owned producer, so the result is a leak or a sharing, not a double
free; but it is a silent fallback where a typed internal error is due.

**Repro** : no current build omits the builtin; the path is read in the code.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/duplicate.rs`.

**Leads** : an internal error when the builtin is missing, or the builtin resolution done once at the
start of the context.

**Guard** : a unit test of `duplicate` with a builtin table that lacks `__string_clone`.

**Size** : S.

### §648 — The choice of lowering for a call lives in the order of an `if let` chain in codegen 🟡

For a `Function` call, codegen tries in order: the floating intrinsic (stamp
`HirFunction.intrinsic`), the vector routine (site stamp, `CallEffect::vector_math`),
the atomic cell (`HirFunction.atomic_lowering`), then the plain call.
Three stamps, on two carriers, written by three passes; their priority exists
only in the order of the branches. The atomic test is repeated in the `Method` arm.

**Repro** : read `lower_call`; adding a fourth stamp requires knowing where to
insert it in the chain.

**Where** : `crates/3-codegen/axle_codegen_lower/src/expr/calls.rs`.

**Leads** : an enumeration stamped by sema, `CallLowering { Plain, FloatIntrinsic, Atomic, VectorMath }`,
read by a `match`. `VectorMath` remains a candidate: codegen keeps the decision
to offer it, which depends on the floating-point mode of the function and of the module.
One more serialised field requires raising `CURRENT_SCHEMA_VERSION`.

**Guard** : the IR tests of the three lowerings, and a test that gives two stamps to the
same call.

**Size** : M.

### §649 — Shape decisions are still taken by codegen from a type or a value 🟡

Found on re-reading the branch, in addition to the comparison strategy (§632):

| Where | What codegen decides |
|---|---|
| `expr/casts.rs`, `NullableUnwrap` | the representation, from the shape of the LLVM value |
| `expr/casts.rs`, `reinterpret` | which of four conversions a single `CastKind::Reinterpret` designates |
| `expr/match_pattern.rs`, `match_const_eq` | string equality or integer comparison, from the HIR type |
| `mem/index/gep.rs`, `IndexAccess::unchecked` | the length source of a vector builtin, by looking at whether the receiver is a local |
| `mem/index/gep.rs`, `gep_shape` | the shape of the GEP, from the type of the receiver |
| `alloc/free.rs`, `lower_free` | header path or plain `free`, from `is_dynamic_array()` |
| `alloc/heap.rs`, `is_class` | the setting of the type tag, from the definition of the type |
| `concurrency/thunk.rs`, `target_abi_args` | the passing of an argument by slot, from `is_static_array()` |
| `concurrency/spawn.rs` | the type of the result slot, stripping `Future` by hand whereas `SpawnKind` already says it |
| `builtins/hash.rs`, `lower_hash_key` | the hashing strategy, from the type of the key |

**Repro** : each line can be read in the file cited.

**Where** : `crates/3-codegen/axle_codegen_lower/src/`.

**Leads** : one stamp per decision, set by the sema pass that already knows the answer
(`CastKind::between` for conversions, `pattern_lower` for the constant pattern, `len_source`
for the vector access).

**Guard** : the `hir-fact-call-in-codegen` lint extended to these type reads, and the existing
IR tests.

**Size** : L, one decision at a time.

### §650 — The release guarded against null is written four times in codegen 🟢

`refcount/dec.rs` (`open_dec_null_guard`), `trait_drop.rs` (`emit_switch`), `free.rs`
(`lower_drop_owned_object`) and `array_free.rs` each open their own guard, emit
the body and close it. Only `dec.rs` has a function for that, and for its own
labels.

**Where** : `crates/3-codegen/axle_codegen_lower/src/alloc/`.

**Leads** : an LLVM kernel door, `NullGuard::open_if(nullability, …)`, which returns
`None` when the value is proven non-null. `free.rs` takes today a `nullable: bool`:
sema would stamp a `PointerNullability` on `DropOwnedObject` and
`DropTraitObject`.

**Guard** : raw IR identical on the benchmarks and `compile_pass`.

**Size** : S.

### §651 — Small duplications noted on re-reading the branch 🟢

| Duplication | Where | Door to create |
|---|---|---|
| the set of trait identifiers, rebuilt by hand | `synth_destructors/mod.rs`, `fields/field_plan.rs`, `program/program_facts.rs`, `escape/handover/entry.rs` | a method of `HirProgram` |
| an indexed access to the default fields, as a literal | `value_gestures/copy_source.rs`, `array_copy.rs`, about eight test helpers | a constructor in `axle_hir` |
| `push_class` / `push_struct` / `push_destructor` | `teardown_set_tests.rs`, `program_facts_tests.rs`, `type_ops_tests.rs`, `template_instances.rs` | a shared HIR test constructor |
| the `condition_is_write_free` guard before each `narrow_true` / `narrow_false` | `bounds/range/interp.rs` | the guard in `narrow.rs` |

`flow/mod.rs` also carries about 1 600 lines of tests under 130 lines of production code: to
be moved into `flow/tests/`.

**Guard** : raw IR identical; the existing tests.

**Size** : S each.

### §652 — The `Walker` of `drop_insertion` copies the program's tables and rereads per function 🟡

Found on re-reading the branch, without changing any proof.

| Finding | Where | Lead |
|---|---|---|
| the `Walker` has about fifty fields, of which sixteen are references already held by `ProgramTables` | `walk/walker.rs`, `walk/for_function.rs` | keep the whole `ProgramTables` in the `Walker` (`self.tables.x`) |
| `binding_writes` walks the body twice per function | `for_function.rs` and `IndexOnlyLocals::of` | pass the set already computed |
| three analyses are empty without any `await` or launch, three others without a local array or string | `AwaitedValues::of`, `HandleStores::of`, `abandoned_future_handles`, `sole_object_owners`, `LocalElementOwners::of`, `StringAccumulators::of` | a shape survey of the body, and each analysis skipped when it reports it empty |
| `returns_fresh::compute` redoes at each round four computations that do not read the verdicts | `program/returns_fresh.rs` | take them out of the loop, like `temps` |
| `OwnedStringProducers` is built three times in the pass | `program_facts.rs`, `returns_fresh.rs`, `OwnedStringFacts` | an accessor on `OwnedStringFacts` |
| the literal `CalleeReturns { facts, proven, dispatch }` is written in seven places, and two `impl FreshTemps` are identical | `ledger/acquisition.rs`, `returns_fresh.rs`, `walker_ops.rs`, `elements/` | one constructor, and a single carrier of `FreshTemps` |
| `Withheld::ReleasedByHand` also covers a release in a deferred body | `ledger/withheld.rs` | a name that says both |

**Guard** : raw IR identical on the benchmarks and `compile_pass`, and the binary
of a multi-crate program; for each skipped analysis, a test that compares its
result with that of the full analysis.

**Size** : M for the `Walker`'s tables, S for each of the others.

### §653 — Duplications and names noted in `drop_insertion`, `relational` and the codegen of runtime calls 🟢

Found on re-reading the branch, without changing anything.

| Finding | Where | Lead |
|---|---|---|
| the hand-written "statements, then result" loop | `relational/`: `invariant/external_write.rs`, `field_mutation.rs`, `literal_writes.rs`, `fault/interproc_fault/call_site.rs`, `container/grow_precondition.rs`, `dataflow/units.rs`, `dataflow/nonneg.rs`, `test_support.rs` | `walk_hir_block`, where the visitor does not redefine `visit_stmt` |
| two twin functions | `relational/fault/fault_lower/kill.rs` | a single one, parameterised by what differs |
| three recognisers of "bare binding" that do not traverse the same wrappers (`peel_casts`, nothing, `peel_transparent`) | `drop_insertion/` | decide whether the gap is intended; otherwise a single door in `axle_hir` |
| `stores_by_handle` returns counts that all equal 1 after filtering | `drop_insertion/handles/` | return a set |
| a `_ =>` arm on `HirExprKind` | three visitors of `drop_insertion`, and `is_pure` in `fault_lower/write.rs` | name the variants |
| names that do not say the thing | `call_hands_over_self`, `BodyBarrier`, `SurrenderedScrutinees::of` (returns a set of parameters) | to rename |
| "declare a runtime symbol then call it", without the arena synchronisation | `concurrency/`: `join_resume.rs`, `thunk.rs`, `await_op.rs`, `discard.rs`, `join_create.rs`, `coro_create.rs`, `args_block.rs`; `builtins/string_clone.rs` | a door sister to `RuntimeCall`, which checks the arguments against the catalogue |
| "declare an intrinsic from the argument types, call it, require a value" | `builtins/bits.rs`, `hash.rs`, `cmp3.rs`, `ops/float_intrinsic.rs`, `ops/cmp/strings.rs` | make the shape of `vector_builtins::call_intrinsic` public |
| the read of the length header then the static tag mask | `builtins/string_clone.rs` (`read_masked_len`), `builtins/strings.rs` | a method of `ObjectHeaders` that takes its tags |
| the synthesised symbol counter incremented by hand | `concurrency/thunk.rs`, `join_resume.rs`, `array_drop.rs` | a method of `ModuleCg` |
| `require_int_handle` also serves for a duration, and then returns the handle's message | `concurrency/await_op.rs` | `require_int` and a message for the duration |
| a diagnostic message as a literal | `loops/range/latch.rs`, `ops/float_intrinsic.rs` | `error::msg` |
| tests outside the naming convention, which redo `param` / `mk_expr` | `loops/idiom.rs` | the module's helpers (`buffer`, `range`, `one_statement_program`) |

**Guard** : raw IR identical on the benchmarks and `compile_pass`; the existing tests.

**Size** : S each, M for the two codegen call doors.

### §654 — Copied recognisers and doors to open in `axle_hir`, noted in the passes and the analyses 🟢

Found on re-reading the branch, without changing anything.

| Finding | Where | Lead |
|---|---|---|
| "this expression is the local `id`" still written by hand, outside `HirExpr::is_local` | `axle_hir_facts/ownership/index_only.rs` (`NamedLocals::is_local`: any local, without identifier, a different contract); `bounds_redundancy/access.rs` (`as_local`, which returns the identifier) | two contracts to name, or to leave as they are |
| the span inherited from a synthesised node, still written by hand in `async_lowering/mod.rs` (`synth`) and `monotonic_break/rewrite.rs` (`build_break_check`) | `Span::inherited_from`, already used by the other passes |
| "this expression mentions the local" in six visitors, which do not all count captures and write targets | `array_idioms/mod.rs` (`references_local`), `upsert_idiom/recognise.rs` (`mentions_local`), `fault_lower/recognise.rs` (`mentions_local`), `drop_insertion/walk/first_store.rs` (`mentions_local`), `auto_vectorize/reduce.rs` (`expr_reads_local`), `unzeroed_alloc/local_uses.rs` | choose one contract, then a single door; `HirExpr::local_reads` and `HirExpr::binding_writes` already exist |
| `unzeroed_alloc/local_uses.rs` asks two questions without naming them: `LocalUseFinder` (`expr_references_local`, `stmt_references_local`) counts a write target as a mention, `BindingMutationFinder` (`stmts_mutate_binding`, `expr_mutates_binding`, `block_mutates_binding`) reads the writes rooted in the binding (field, element) | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/unzeroed_alloc/local_uses.rs` | two named doors in `axle_hir` (a mention that includes the targets, a rooted write), then migrate |
| four queries that are not call resolution | `axle_hir/src/program/query/call_resolve.rs`: `value_type_trait_closure`, `ctor_fid_by_class`, `fn_id_by_name`, `resolve_value_method_fid` | file them with `implemented_trait_closure` and the class queries |
| names | `is_inert_value_ty` and `is_inert_value_type` (one letter apart), `VectorElem::is_signed` (true for a float), `VectorShape::new` (positional constructor) | to rename; a literal for `VectorShape` |
| the literal `HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)` repeated in the tests | `axle_hir/src/expr/predicates.rs` | the `expr_of` helper that the tests of `call_target.rs` already have |

**Guard** : raw IR identical on the benchmarks and `compile_pass`; the existing tests. For
`may_throw`, a test that adds a variant and sees the compilation break.

**Size** : S each.

### §655 — Findings from re-reading the sema kernel, `axle_hir_facts` and the checks 🟡

Found on re-reading the branch, without changing anything.

**Kernel (`axle_sema_kernel`)**

| Finding | Where | Lead |
|---|---|---|
| two union-finds, one of which indexes directly where the other goes through `.get()` | `ownership/backing.rs` (`Backings`), `ownership/sharing.rs` (`SharingLedger`) | a `UnionFind` whose caller chooses the survivor |
| `KernelError::Schedule*` copies `OrderError` variant by variant | `error.rs` | `KernelError::Schedule(OrderError)` |
| `ParamIndex::of` adds `start + param` without saturation, whereas `nodes_of` saturates | `axle_hir_facts/src/call/param_index.rs` | compare `param < end - start` |
| the test helper `edge(dbc, hi, lo, c)` copied eight times, `GRID_EDGES` and `grid_store` twice | `relational/`, `bounds/` | a shared test module |
| the fields `by`, `plan`, `origin` of `ResourceState` without docs | `ownership/resource.rs` | document them |

**Repro of `check_order`** : the table `[Lower "x"]`, `[Optimise "w" provides ["x"]]`,
`[Lower "y" requires ["x"]]` is refused by `RequiresOptionalPass { optional: "x" }`
although `x` is mandatory.

**`axle_hir_facts` and `axle_hir`**

| Finding | Where | Lead |
|---|---|---|
| "the locals a `for` pattern binds" written by hand | `place/storage_names.rs`, `handle_flow/walk/control.rs` (`pattern_locals`), `loop_arena_scope/annotate.rs`, `licm/invariance.rs`, `loop_invariant_divisor.rs`, `branch_outline/region.rs`, `gather_prefetch/declared.rs`, `relational/graph/cfg/stmt.rs` | `HirForPattern::locals() -> &[LocalId]` |
| three recognisers of a place's root, with different contracts (depth, `SelfExpr`) | `place/root.rs`, `place/receiver.rs`, `StorageName::root_of` | say in each doc how it differs from the other two |
| bare `u32` identifiers | `PlaceRoot::Local(u32)`, `RootBinding::{Param, Local}(u32)` | `LocalId`, `ParamId` |
| a `_ =>` arm on `HirTypeDef` | `ownership/retention.rs`, `build` | name the variants |

**Checks and sema constructor**

| Finding | Where | Lead |
|---|---|---|
| a larger fixed point written by hand: a local survives if each write is a bare function or the copy of a local that survives | `hir_checks/concurrency/closure_capture.rs`, `env_free_locals` | `dataflow::conjunctive::Requirements` |
| two "writes of each local" visitors of the same shape | `closure_capture.rs` and `handle_origins.rs` (`LocalWrites`) | a single one, which returns what both read |
| `try_eval` and `eval_operand` repeat the same three arms | `int_eval/mod.rs` | `eval_operand` calls `try_eval` then checks the width |
| two purity tests of a place that do not traverse the same shapes | `assignment/compound.rs` (`expr_is_pure_chain`), `drop_insertion/fields/field_store.rs` (`is_pure_place`) | a door on `HirExpr` / `PlaceRef` |
| `peel_local` redoes `peel_casts().reads_local()` | `idioms/array_idioms/alias.rs` | call it |
| `resolve_class_method` / `resolve_type_method` are free functions on the program | `hir_checks/traits/trait_conformance.rs` | methods of `HirProgram` |
| the test helpers `Count`, `user_function`, `count_in` copied | `lambda_capture.rs`, `compound.rs`, `rmw.rs` | `crate::tests` |

**Guard** : for `check_order`, a table test that supplies a label already carried; for
the rest, raw IR identical and the existing tests.

**Size** : S each; M for the shared union-find.

### §656 — Findings from re-reading the comments in `drop_insertion`, the HIR constructor and `peephole` 🟢

Found on re-reading the branch, without changing anything.

| Finding | Where | Lead |
|---|---|---|
| the inversion and flipping of a `CmpOp` written six times; the variant of `null_propagate` deliberately leaves out the operators other than equality | `numeric/peephole.rs` (`invert_cmp`), `bounds/range/narrow.rs` (`negate_cmp`, `flip_cmp`), `hir_builder/bounds/propagate.rs`, `hir_builder/narrowing/null_propagate.rs`, `peephole/three_way.rs` | `CmpOp::inverted()` and `CmpOp::mirrored()` in `axle_hir` |
| `projected_element` returns `(Place, &HirExpr, bool)` and `reject_projected` takes that boolean | `drop_insertion/elements/reclaim_proof.rs` | a two-variant enumeration |
| six parallel `HashSet<LocalId>` sets | `drop_insertion/reclaim/local_reclaim.rs`, `Scan` | one record per local |
| two twin walks over a set of candidates, with different policies (teardown, resumption within a scope) | `elements/elem_disqualifier.rs` (`Disqualifier`), `elements/reclaim_proof.rs` (`OwnershipScan`) | a common walk parameterised by the policy |
| `element_read` reads the receiver without `peel_transparent`, `bare_candidate` removes it | `elements/elem_disqualifier.rs` | decide whether the gap is intended |
| three synthesised constructors of the same shape, which differ by the body, `is_native`, `throws` and `link_symbol` | `hir_builder/stdlib_class/register.rs` | a common constructor that takes these four answers |
| `use` lines in the middle of a function body | `stdlib_class/register.rs` | at the top of the file |
| a `_ => {}` arm on `HirStmtKind` | `async_lowering/normalize.rs`, `Hoister::rewrite_stmt` | name the variants |
| three clones before replacing `expr.kind` | `numeric/peephole.rs`, `try_rewrite_bool_pattern` | a `mem::replace` |
| sketch comments in the body of large tests | `async_lowering/mod.rs` | the test's doc |

**Guard** : raw IR identical on the benchmarks and `compile_pass`; the existing tests.

**Size** : S each; M for the common walk of the two element proofs.

## §716. The storage deciders still outside the centre (rest of batch D) 🟡

Plan : §0.G of `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md`.

Every storage into an owning target carries the verdict of the reclaim that examined it, and the
one that carries none is an internal error (`store_without_release_verdict`). Remaining:

| Object | What must be built |
|---|---|
| reading of the decision | the reclaims conclude then deposit; they do not read the deposited decision to emit the release |
| declared leaks of the storages | `DisplacedOwnerUnproven` (local that `local_reclaim` does not prove sole owner alone, `q = p` towards a nullable, array of arrays) and `DisplacedValueShared` on the local side (`s ??= v`, `x = f(x)`) remain declared leaks; `AXLE_OWNERSHIP_AUDIT` lists them |
| writes of the base constructor | a first storage of an inherited field is declared `DisplacedStoreUnplaced` for lack of knowing whether `super(..)` wrote it; a method call on `self` that writes the field before the first storage is not seen |

Still retained by §696: a member of an alias set stored under a branch or in a loop
that an output value names, that a later copy names, or that flows into a non-primitive
returned value; an array whose slots own a storage.

A call result that may be an alias (`hands_over` false) stays retained by design; only a `ReturnedStorage::Param { index }`
verdict would prove part of it.

Deciders still outside the centre: hand-over on the task side (`ArgHandover`: the verdict
per argument of `spawn` lives on `HirSpawn`; `moved_out` and `payload_binder_move` reread
it through `frame_gives_up`, `value_positions` through `departure_kinds::handed_over_kind`, instead
of a key row `(spawn node, argument index)`), join and thread result (no table has a single
writer for the release of the thread result), and:

| Decider | What remains |
|---|---|
| `refcount_balance` / `object_sharing` | the balance of the counts (`SharingLedger`, the `RefcountInc` of aliases) is not deposited in the `DecisionTable`: only `Counted` is. The exit dec of a strong `Shared<T>` binding (`walk/decl.rs`, the `match` binder in `walk/stmt.rs`) is decided on the spot, without a deposited `CountVerdict` verdict nor closure against the `RefcountInc` placed by `refcount_balance` (the pairing inc → binding is positional, to build). The `Borrows` elision has only one decider left (sema), held by `axle_sema/tests/refcount_borrows_agreement.rs` |
| `register_cleanup` | the only records without claim that remain are these two strong sites and the two readers of `field_store`; `check_release_filed_through_one_door.sh` refuses any other |
| destructor per type | `owned_strings` / `shared_slots` are a single decision (`synth_destructors/field_payloads.rs`) read by the destructor and by `FieldPlan`; the shape of a field's release is still chosen by its type (`owned_field_cleanup`), recomputed by `synth_destructors/plan.rs` and by `fields/field_plan.rs`: a `FieldReleases` computed once first awaits an agreement check of the two on the corpus |

**Known blockers** (noted while handling this batch):

- destructor per type computed once (`FieldReleases`): `synth_destructors/plan.rs` and
  `fields/field_plan.rs` run on two programmes (before and after the transformations);
  an agreement check on the corpus first, then a design of the table;
- `CountVerdict` per counting site: closing against the `RefcountInc` requires pairing each
  increment with its binding, yet the increments are prefixed instructions located by
  position; a naive closure would produce false internal errors;
- key `(spawn node, argument index)` and single table of the thread result: to be done together,
  in `escape/handover/{stamp,last_use}.rs` and `hir_analyses/memory/thread_result_release.rs`.

**Guard** : corpus green at each step, samples `-O 0 --alloc-stats` and `-O 2`,
`ALLOC_UNBALANCED` markers removed when they become false.

## §753. The cleanup from the review of the diff of `fix/ledger-sweep` is not finished 🟡

An 8-batch review of the diff `main..fix/ledger-sweep` found about 350 findings; the S1s are
settled or refuted, and a large part of the S2/S3s is corrected. The rest, checked still
present at `ceee8feca`:

| Area | Finding | Targeted fix |
|---|---|---|
| `synth_destructors` | `CleanMoveIns` computed before and after the inliners (the call verdicts, for their part, go through `ProgramCallees::solved_returns` and `drop_insertion` refuses a refinement that loses one) | a stamp read, or an agreement check on the corpus |
| `bindings/` | unit tests absent for `departing.rs`, `caller_owned_params.rs`, `flag_in_place.rs`, `result_names.rs`, `owner_set.rs`, `flag_statements.rs`; `departing.rs` and `flag_candidates/scan.rs` near the ceiling | one test per file seen red, `BeyondUse` and `verdict` in their files |
| `launch_result/proofs.rs`, `result_alias.rs`, `drop_insertion/bindings/call_moves.rs`, `hir_checks/concurrency/async_check/lent_launch.rs`, `escape/handover/fate.rs`, `async_lowering/mod.rs` | `result_may_borrow_arguments(ty, hands_over: bool)`: a positional `bool` (CONV-015) read by six sites across four batches | an enum `HandsOver::{Yes, No}` in the predicate, the six calls changed together |
| `reclaim.rs`, `clean_move_ins.rs`, `drop_insertion/{bindings/sole_use_temps,elements/elem_ownership,fields/disqualifier}.rs`, `synth_destructors/shared_slots.rs` | `is_safe_move_in(.., &HashSet<u32>)`, `CleanMoveIns` and `FreshTemps::is_sole_use_fresh(u32)` carry bare local ids (CONV-016) | `HashSet<LocalId>` and `is_sole_use_fresh(LocalId)`, implementers of `FreshTemps` included |
| `drop_insertion/bindings/value_positions.rs` (`kept_argument_kind`) | asks `holders_of` again after `CallMoves::keeps_argument` to choose `Container` or `OwnParam`: the output to a container is decided by two predicates | a method `OwnershipFacts::departure_of(..)` consumed by `CallMoves`, `value_positions` and the escape visitors |
| miscellaneous | the remaining S3s of `report1`/`report3` (the "departure" vocabulary, `//!` headers of 30+ lines, names) | as the passes go |

The review reports are not versioned; this table is the work list.

**Guard** : `axle_internal_lint`, `check_release_filed_through_one_door.sh`, and the full pass.

**Size** : M.

## §792. What the review of `hir_checks`, `codegen`, `lint` and `cli/tests` left behind 🟡

Findings checked present, not corrected in the same batch:

| Area | Finding | Targeted fix |
|---|---|---|
| `hir_checks/flow/assignment_flow.rs`, `ownership/closeable_check/flow/expressions.rs`, `ownership/place_aliases.rs` | an `async { }` block is read in three ways: assignments counted as certain (E0010), lenient release (closeable), `Straight` (place aliases) | a single reading carried by `AssignmentFacts`; the reading "runs on another task" is the strictest for E0010 and changes what is accepted, to be measured on the corpus |
| `closeable_check/release.rs` (`ReleaseRules::handed_over_by`) and `ownership/flow/walk/expr.rs` (`hand_off`) | the rule "which operands this expression hands over" is written twice | a method of `axle_hir` next to `expr/hand_off.rs`, read by both |
| `HirLocal::static_buf_count` (`axle_hir_facts/src/place/counts.rs`) | the rule "never read raw" has no mechanical door: the field remains `pub` | an `axle_internal_lint` pass that refuses reading the field outside `counts.rs`, with a fixture rejected and one accepted |
| `hir_checks/flow/definite_assignment` | `x += 1` on an unassigned local defines it without a read: `let x : i32; x += 1; return x;` is accepted | refuse the implicit read of a `Compound` / `IncDec`, or document the acceptance; `compile_fail` sample |
| `axle_codegen_lower/src/loops/range/latch.rs` (`StepFlags::within`, `LatchOverflow::of`) | codegen composes nsw/nuw from three stamps and a local enum | sema stamps the step's flags on the loop metadata, next to `inclusive_step`; the table of `codegen/lowering/loops.md` moves to the stamps page |
| `crates/6-tools/axle_cli/tests/*.rs` | six test binaries include `integration/scratch.rs` in full, with `#[allow(dead_code)]`, for `unique_nonce` alone | a minimal support file that all include |
| `axle_mcp/src/introspect/own.rs` (`owns_storage`) | re-derives the case "buffer promoted inline" from the `let` initialiser; `HirLocal::owns_heap_storage` no longer exists and the raw field is closed by `BufferCounts` | a method in `axle_hir_facts::place::counts` (`names_heap_storage`, with no trusted count), called by `own.rs`; `axle_own` test with a promoted buffer that is not the direct initialiser of a `let` |

**Guard** : `axle_internal_lint` for the field's door; one sample per behaviour changed.

**Size** : M.

### §780 — The two walks of occurrences in `elements/` each carry their own line table 🟡

`elem_disqualifier.rs` (teardown) and `reclaim_proof.rs` (reclaim) each decide `element_store`,
`element_read`, the reading of `arr.length`, `note_discarded_store` and the uniqueness
of the stored object (`stores_fresh_object` against `moves_in_unique_object` / `is_fresh_buffer`).
Only the loan of the whole array (`CalleeReturns::lends_buffer_of`) and the list of kinds
without a row (`unrowed_kinds.rs`) are written once. The two proofs are deliberately unequal
(the second refuses a second name, a projection that names storage), so the common table must
be generic over the candidate key (`LocalId` against `Place`) and carry the gap as data.

**Repro** : no symptom; a row added on one side only lets the two proofs conclude differently
on the same array.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/elem_disqualifier.rs`,
`elements/reclaim_proof.rs`.

**Guard** : the tests of `elem_ownership` and of `reclaim_proof`, plus one test per shared row seen
red without it.

**Size** : M.

### §781 — `clean_move_in_locals` is re-derived by three readers of `drop_insertion` 🟡

`LocalElementOwners::of` (`elements/element_reclaim.rs`), `owned_array_producers.rs`
and `unique_array_params.rs` (`with_element_facts`) call back `clean_move_in_locals(f, ..)` and walk
the body again, whereas `CleanMoveIns` announces that each reader reads its table. The table is
built in `program/program_facts.rs` after `OwnedArrayProducers::compute` and `UniqueArrayParams::compute`:
it must be built before them, carried by `OwnedArrayInputs` and by the entries
of `walk/for_function.rs`, then read `in_body(f)`. The same `own_params` and `FrameFacts` sets
are built twice in `element_reclaim.rs`. To verify: the table is computed on the body before any rewriting,
`walk/for_function.rs` reads the body at the moment of the walk.

**Repro** : no symptom; the cost is a re-traversal per body and per caller.

**Where** : `elements/element_reclaim.rs`, `elements/owned_array_producers.rs`,
`elements/unique_array_params.rs`, `program/program_facts.rs`, `walk/for_function.rs`, all under
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

**Guard** : the `alloc_balanced` sweep and the tests of `element_reclaim` (a body rewritten between the
construction of the table and the walk must not change the verdict).

**Size** : S.

### §818 — The fixpoint of `purity` is hand-written, and its ceiling exit is silent 🟡

`hir_analyses/effects/purity.rs` (`run`) iterates `classify_function` over all bodies until
a pass changes nothing, at most `functions.len() + 1` passes, updating the table in place
(Gauss-Seidel): a caller classified after its callee in the same pass already reads the new entry.
The ceiling is argued from the longest call chain, but nothing checks it: if the argument
fails (a non-monotone step), the loop exits at the ceiling and `program.purity` receives a partial
table, and nobody knows. The kernel only has a pass-by-pass fixpoint
(`dataflow::iterate_to_fixpoint`); it lacks the in-place variant.

**Repro** : no known symptom; the defect is the absence of a verdict at the exit.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity.rs` (`run`, `classify_function`) ;
`crates/2-sema/axle_sema_kernel/src/dataflow/` for an in-place engine that returns a
`#[must_use]` verdict (converged or capped).

**Guard** : a kernel test where a non-monotone step reaches the ceiling and returns the refusal; in
`purity`, a ceiling exit that falls back to `PurityInfo::default()` for each function, seen red
without the fix.

**Size** : S.

### §819 — The rule "a shift is taken modulo the width" is derived twice 🟢

The HIR constructor inserts the mask `n & (width - 1)` on a shift's count
(`hir_builder/expr/binary/shift_count.rs`), and the interval layer re-derives it
(`Interval::shift_count_in`, `axle_sema_kernel/src/interval/bitwise.rs`, called by
`axle_hir_facts/src/int/transfers.rs`). After the `&` transfer, the masked count is already within
`[0, width - 1]`. The `bit_binary` transfer also computes `shift_count` for `&`, `|` and `^`, where
it serves no purpose. To check first: does every shift that reaches the interval layer carry the mask
(rebuilt bodies, precompiled stdlib, synthesised nodes)? If so, one source is enough; otherwise the
second is a defence to name as such.

**Repro** : no symptom; two statements of one fact.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/shift_count.rs`,
`crates/2-sema/axle_sema_kernel/src/interval/bitwise.rs` (`shift_count_in`),
`crates/2-sema/axle_hir_facts/src/int/transfers.rs` (`bit_binary`).

**Guard** : the interval tests for shifts and a `range` test on `x << n` whose `n` exceeds
the width.

**Size** : S.

### §820 — `ExitFrames` keeps three parallel stacks that nothing ties together 🟡

`axle_sema_kernel/src/ownership/exits/frames.rs` keeps `loops: Vec<usize>`,
`handlers: Vec<Handler<H>>` and `regions: Vec<Region>`, pushed and popped together by
`enter_loop`, `enter_handler`, `leave_loop`, `leave_handler` (`exits/leave.rs`). A call that forgets
one of them puts them out of step without anything saying so. A single stack of `(Region, floor)`,
from which the other two are derived, makes the disagreement impossible.

**Repro** : no symptom; one nesting structure written three times.

**Where** : `crates/2-sema/axle_sema_kernel/src/ownership/exits/frames.rs`, `exits/leave.rs`.

**Guard** : the `exits` tests (crossed exits refused, `LoopFrameMismatch`) unchanged, and a test
where an entry without a matching exit is refused as a value.

**Size** : S.

### §821 — `ScopeStack::iter` sorts each frame on every call 🟢

`axle_sema_kernel/src/scope.rs` (`iter`) collects then sorts each frame's bindings on every call,
to yield a stable key order. Codegen calls it
(`axle_codegen_lower/src/ctx/scope_stacks.rs`, `emit_state.rs`). To measure first: are these
calls on a per-instruction path? If so, keep the order in storage (a `BTreeMap` per frame) or give
the reverse lookup its own ordered access.

**Repro** : no measured symptom; an `O(n log n)` sort per frame and per call.

**Where** : `crates/2-sema/axle_sema_kernel/src/scope.rs` (`ScopeStack::iter`) ;
`crates/3-codegen/axle_codegen_lower/src/ctx/scope_stacks.rs`.

**Guard** : the `scope.rs` tests on key order; the compile time of `blockland` before
and after.

**Size** : S.

### §822 — `Graph::of` silently drops an edge whose endpoint is not numbered 🟡

`axle_sema_kernel/src/relational/graph/layout.rs` (`Graph::of` and `out_edge_offsets`) skips an edge
for which `endpoints_of` does not find both nodes (`continue`). Dropping a constraint makes the
distances looser, so the answer stays safe, but nobody learns that a constraint was lost: a
numbering defect becomes a missed elision with no trace. The dropped edges must be counted on the
`Graph`, and `relax` must answer with a refusal when the count is not zero, or prove that no edge
can miss its numbering.

**Repro** : no known symptom.

**Where** : `crates/2-sema/axle_sema_kernel/src/relational/graph/layout.rs` (`Graph::of`,
`Numbering::endpoints_of`, `out_edge_offsets`).

**Guard** : a kernel test that builds a `Dbc` whose key escapes the numbering and sees
the refusal.

**Size** : S.

### §823 — Two forward solvers in the kernel: `solve_forward` and `forward_dataflow_widened` 🟡

The kernel keeps the worklist solver (`dataflow::solve_forward`) and a pass-by-pass solver
with widening (`forward_dataflow_widened`, `dataflow/forward.rs`), whose only production caller
is the relational layer (`bounds/relational/dataflow/flow.rs`, `run_dataflow`). Two engines
for one question must stay in agreement on convergence, widening and refusal.
Port `flow.rs` onto `solve_forward` (with its widening) and delete the pass-by-pass solver.

**Repro** : no symptom; a second engine to keep right.

**Where** : `crates/2-sema/axle_sema_kernel/src/dataflow/forward.rs` (`forward_dataflow_widened`),
`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/flow.rs`.

**Guard** : the relational suites and the `bench_check_inventory` inventory unchanged after the
port; the kernel tests on widening ported to `solve_forward`.

**Size** : M.


### §844 — The escape analysis reads the inside of `drop_insertion`, a pass that runs after it 🟡

The `escape_analyse` line (pre-checks) imports `drop_insertion::CallMoves`,
`drop_insertion::TakenFields`, `drop_insertion::program::returns_fresh` and
`drop_insertion::program::callee_returns::TraitDispatch`; `hir_analyses::memory` re-exports
`drop_insertion::{CalleeReturns, ProgramCallees}`. The two lines therefore read the same proofs,
which is intended, but an upstream line depends on the internal modules of a downstream pass: their
visibility had to be widened, and the recipe for the result tables is written twice
(`escape/result_tables.rs` and `drop_insertion/program/program_facts.rs`), at two different windows
of the pipeline.

**Repro** : no symptom; a dependency that climbs the pipeline.

**Lead** : move into a neutral module of `hir_passes/memory/` (or `hir_analyses/memory/`) what the
two lines read: `CallMoves` and its spine walk, `returns_fresh` with the proofs it composes
(`parked_locals`, `sole_use_temps`, `transferred`, `taken_element`, `fresh_locals`,
`path_verdict`), `TakenFields`, and a single constructor for the result tables, called by both
lines. `drop_insertion` and `escape` then no longer import from one another.

**Guard** : a `check_*.sh` gate that refuses `drop_insertion::` under `escape/` and under
`hir_analyses/`, with `escape/result_tables.rs` in its rejection fixture; the `escape` and
`drop_insertion` suites unchanged.

**Size** : L.

### §845 — The escape analysis and `drop_insertion` strike the coroutine frame off on two conditions 🟡

`drop_insertion` strikes a coroutine's frame off as the holder of an argument as soon as the result
cannot borrow the arguments and the argument is not copied (`CallMoves::argument_holders`). The
escape analysis strikes it off only for a call that an `await` consumes in place
(`EscapeCollector::mark_call_argument`, `awaited_in_place`). On an `async` call not awaited in place
whose result may borrow an argument, the escape analysis stamps `Escapes` (someone else releases)
while `drop_insertion` records the caller's release and `async_lowering` records nothing for the
frame. Safety then rests on the refusal `async_check::lent_launch`, which neither of the two passes
sees.

**Repro** : no known symptom; the shape is refused downstream.

**Lead** : a verdict set on the call node by the escape analysis (which holds the argument once the
call is returned), read by `drop_insertion` and `async_lowering`, in place of the two readings.

**Guard** : a test that builds the call not awaited in place and reads the same verdict on both
sides.

**Size** : M.

### §846 — Facts of `drop_insertion` computed at two windows of the pipeline 🟡

Three questions are asked twice, on bodies that have changed in the meantime:

| Fact | First reading | Second reading |
|---|---|---|
| `TakenFields` | `returns_fresh` and the escape analysis, on the raw body | the walk, after the `first_store` and `own_param_binding` fold-back |
| `SoleUseTemps` / `LiteralTakeover` | the field plan, on the body not yet folded back | the walk (`carried_fields`, `value_positions`) |
| result tables (`returns_fresh`, chains, `CalleeVerdicts`) | `escape/result_tables.rs` | `program_facts.rs`, after `own_arg_temps`, `rebound_shared_params`, `refcount_balance` |

Today every gap leans toward a leak (the fold-back only adds freshness), but nothing enforces it.
`own_param_binding` also judges each parameter on a copy of the function in which it alone is bound,
then binds all the admitted ones at once.

**Repro** : no known symptom.

**Lead** : fold the first stores over the whole program before `ProgramFacts`, then compute once per
function, in `ProgramTables`, what the two windows read; failing that, a corpus test that compares
the two readings. After `own_param_binding`, refuse (E0001) a body one of whose `TransferredParam`
belongs to no planned set.

**Guard** : the corpus test that compares the two readings of each fact.

**Size** : L.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §881 — Several folders of `hir_builder` and `hir_codegen` are named for a mix of subjects, and `hir_builder/expr` holds 110 files 🟢

The folders do not say what they hold. `hir_builder/pre_passes` (23 files) mixes pre-registration (`preregister_*`, `register_refusals`), global constants (seven `global_const*`/`folded_const` files), three checks, the `@target` filter and the `use` resolution. `axle_codegen_lower/src/concurrency` (23 files) mixes the launch, the join, the hand-over of results and the coroutines. `axle_codegen_lower/src/expr` holds three `match_*` files and the calls beside the conversions. `hir_builder/type_def` (19 files) mixes traits, classes and layouts. `hir_builder/stdlib_class` mixes the synthesis of stdlib classes and the monomorphisation of every generic class, user classes included. `hir_builder/expr/dispatch/` holds the calls, the concurrency and the intrinsics, which is not dispatch. Five files sit loose at the root of `hir_builder` (`api.rs`, `scope.rs`, `rebound.rs`, `module_key.rs`, `declaration_visitor.rs`).

Repro: `ls crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes` lists 23 files of unrelated subjects; the same construct has different folder names on each side (`expr/mem/` against `alloc/` + `aggregates/` for allocation, `expr/access_grp/` against `mem/` for access).

MISSING FACT: a folder per subject, with the same name for a construct on both sides (the two `vector_builtins` folders, one per crate, are the model). Each move is one folder per commit, with `axle_doccheck` and the `kind-match-outside-dispatcher` allowlist updated in the same commit; the emitted IR must stay identical.

**Guard**: the IR of the benchmarks and the `compile_pass` samples is byte-identical before and after each move; `axle_doccheck` resolves the moved paths in the docs.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/` (`passes/`, `expr/dispatch/`, `stdlib_class/`, `type_def/`, root files), `crates/3-codegen/axle_codegen_lower/src/` (`concurrency/`, `expr/`), `crates/7-dev/axle_internal_lint/` (allowlist).
**Size**: M
**Source**: `.claude/audit/architecture/ARCHITECTURE_LOWERING_AND_EMISSION_LAYOUT_2026-11-11.md`, section 3 (no ledger id before this entry).

### §882 — `HirStmt` has no identity, and desugared statements keep no origin mark 🟢

A `HirStmt` is `{ span, kind }` with no id (`crates/0-base/axle_hir/src/stmt/mod.rs`, struct `HirStmt`), whereas every expression node carries a `HirNodeId`, and ten `HashMap<HirNodeId, _>` tables key proven facts on it (`crates/0-base/axle_hir/src/ids.rs`). A statement that a fact must name (a condition, a release) therefore has to be found through its enclosing expression or its position. The forms that sema desugars (`for-of`, destructuring, string interpolation, `?.`) also leave no trace of their source shape: the AST shape is lost at lowering, and the day an HIR pass or a diagnostic needs it, nothing carries it.

Repro: a statement rebuilt by `refresh_stmt_ids` (`crates/0-base/axle_hir/src/build/id_refresh.rs`) is "unstamped in every id-keyed table" by its own doc comment; no statement-level key exists to follow it.

MISSING FACT: a stable identity on `HirStmt` (a `HirStmtId` newtype allocated like `HirNodeId`) and an `Origin` enumeration recording the source form of a desugared statement. Both are serialised fields: the change bumps the blob schema (CURRENT_SCHEMA_VERSION, METADATA_VERSIONS.md).

**Guard**: a sample whose statement-keyed fact survives a clone of its enclosing block (fails without the id); a `--emit=hir` check that a `for-of` statement reports its `Origin`.
**Where**: `crates/0-base/axle_hir/src/stmt/mod.rs` (`HirStmt`), `crates/0-base/axle_hir/src/build/id_refresh.rs`, `crates/0-base/axle_hir/src/ids.rs`.
**Size**: M
**Source**: `.claude/audit/architecture/ARCHITECTURE_AST_HIR_VOCABULARY_2026-11-11.md` ("Information the AST has and the HIR does not keep"); the ARCHITECTURE_SEMA_CODEGEN_BOUNDARY file's "HIR gaps" line points here too.

### §889 — The internalisation knob is off by default: a binary path that forgets it emits external user functions 🟢

`internal_linkage_default` (`crates/3-codegen/axle_codegen/src/compiler/mod.rs`) is `false` by default; only the CLI (`crates/6-tools/axle_cli/src/pipeline/mod.rs`) and the MCP (`crates/7-dev/axle_mcp/src/compile/mod.rs`) set it, and the blob-bitcode path forces it to `false`. A future consumer of `Compiler` that omits it emits user functions as `External`, so IPO and ICF collapse for that path silently. The post-link pass `internalize_post_link` is the safety net, but it runs only when the stdlib bitcode is merged (`crates/3-codegen/axle_codegen/src/compiler/pipeline.rs`, the `stdlib_merged` gate).

MISSING FACT: either every final-binary emission path is required to set the knob (a check), or the internalisation of a final executable is decoupled from the stdlib merge.

**Guard**: a test that every final-binary emission door either sets `internal_linkage_default` or runs `internalize_post_link` with the stdlib merged.
**Where**: `crates/3-codegen/axle_codegen/src/compiler/mod.rs`, `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs`, `crates/3-codegen/axle_codegen/src/compiler/emit.rs`, `crates/6-tools/axle_cli/src/pipeline/mod.rs`, `crates/7-dev/axle_mcp/src/compile/mod.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_SYMBOL_VISIBILITY_2026-07-13.md` (S4 knob).

### §896 — The `Stack` closure tier is safe only if the escape analysis is complete; two escape routes have no sample 🟡

A closure whose environment is classed `EnvTier::Stack` puts its environment in the creator's frame (`crates/3-codegen/axle_codegen_lower/src/closures/mod.rs`, `build_entry_alloca`). The tier is downgraded from `Heap` only when the escape promoter (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/promoter.rs`) proves the closure does not escape. If one escape route is missed, a closure that outlives its frame keeps a dangling environment: a use-after-free at the first capture read. The codegen transcribes the tier and has no guard of its own. The two routes the sample set does not exercise are a capture into another closure and a store into a heap object's field; the sema code for them exists (`store_lands_in_frame` / `mark_if_heap` and the E0700/E0731 refusals) but no `compile_pass` sample holds it.

Repro: a program that captures a local into a closure, passes that closure into a second closure, and stores a closure into a field of a heap object; run it under `--alloc-stats` and a sanitizer; each escaping environment must be tiered `Heap`.

MISSING FACT: none in the analysis; the missing part is the guard, which is a sample per route plus a fail-safe rule: whenever the escape analysis cannot decide, the tier falls back to `Heap`, and that fallback is an asserted default rather than a convention.

**Guard**: two `compile_pass` samples (capture-into-closure; store-into-heap-field) whose run reads the captured value after the creator returns, and an assertion test that an undecided escape yields `Heap`.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/promoter.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/collector/mod.rs`, `crates/3-codegen/axle_codegen_lower/src/closures/mod.rs`, `tests/samples/compile_pass/functions/` (new samples beside `closure_capture_*.axle`).
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_CLOSURE_CAPTURE_2026-07-13.md` (S1 F2 latent; the `environment-layout` part is in §623).

### §897 — The enum discriminant is not cross-checked against the payload variant in codegen, and the union alignment coupling is implicit 🟢

Codegen reads two fields of one pattern: `discriminant` (compared with the tag, `crates/3-codegen/axle_codegen_lower/src/expr/match_enum.rs`) and `variant_index` (selector of the payload struct, `variant_payload_struct`). Nothing ties them to the same variant. The pattern lowering sets both together (`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`), so the risk is low, but a divergent stamp would compare the tag against one variant and destructure the payload of another. Separately, the re-interpreted payload load (`bind_enum_payload`) is safe only because the union storage is aligned to the maximum of the variant alignments (`crates/3-codegen/axle_codegen_lower/src/types/decl_types.rs`, `union_storage`); that coupling is written nowhere.

Repro: none at run time (the stamps agree today); a unit test that builds a pattern whose `discriminant` and `variant_index` designate two variants must fail, once the check exists.

MISSING FACT: either the codegen derives `discriminant` from `variants[variant_index]` (one source), or a debug assertion ties the two; and a comment at `bind_enum_payload` states the alignment invariant of the union storage.

**Guard**: a unit test in `match_enum` that a mismatched `discriminant`/`variant_index` pair is rejected by the assertion; an IR test that the union alignment equals the maximum of the variant alignments.
**Where**: `crates/3-codegen/axle_codegen_lower/src/expr/match_enum.rs` (`bind_enum_payload`, the discriminant compare), `crates/3-codegen/axle_codegen_lower/src/types/decl_types.rs` (`union_storage`).
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_ENUM_DISCRIMINANT_LAYOUT_2026-07-13.md` (S3 F1, S4 F3; the F2 bit-pattern comment is optional and not staged).

### §898 — A user downcast (`as`) is trusted at run time: no compile_fail sample holds the reassignment between the `is` proof and the cast 🟡

`x as Derived` is accepted only after a static `is` proof (`downcast_without_is_proof`, `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/type_ops.rs`), and the cast then becomes a pointer reinterpretation with no tag check. The proof is a dataflow fact: it is valid only while the variable keeps the narrowed class. The narrowing is dropped at a reassignment (`TypeScope::clear`, pinned by the unit test `clear_reassign_drops_narrowing_across_frames`), but no `compile_fail` sample exercises the case, and no run-time check backs the proof. A proof that survived a reassignment would reinterpret an object of another class.

Repro (to be run): `let x : Base = Derived(); if x is Derived { x = Other(); let d = x as Derived; use(d.field); }`, expected a compile refusal; the sample is the guard.

MISSING FACT: none in the analysis; the missing parts are the samples that lock the proof against reassignment and aliasing, and optionally a debug-mode tag check at the cast (the mirror of the default arm of trait dispatch).

**Guard**: `tests/samples/compile_fail/` samples for the reassignment and the alias cases, which must be rejected; a debug-build run that aborts on a tag mismatch at the cast.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/type_ops.rs` (the `is` proof and the downcast), `crates/3-codegen/axle_codegen_lower/src/expr/casts.rs` (the cast lowering), `tests/samples/compile_fail/`.
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_RTTI_TYPEID_2026-07-13.md` (S3 F2; the F1 asymmetry is closed).

### §899 — The tier of a stack-promoted value is pinned only by a comment; no single `tier_of(alloc_expr)` door guards it against `type_tier()` 🟢

After escape promotion the allocation expression becomes `StackAlloc` while the local keeps the type `HeapOwned` (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/promoter.rs`, "Type annotation is intentionally kept as HeapOwned"). The tier of such a value is therefore the allocation variant, and `HirType::type_tier()` (`crates/0-base/axle_hir/src/ty/tier.rs`) answers `Heap`. Every current reader uses the variant, and `tier.rs` says in its own doc that a caller deciding what to emit must read the node; nothing enforces it. A future pass that derives the tier from the type would emit a `free()` on a frame alloca (undefined behaviour). Separately, codegen forces `Alloca` on owned string locals by combining `slot_class` with `owns_ffi_string` (`crates/3-codegen/axle_codegen_lower/src/stmt/var_decl.rs`); that override belongs to one sema decision.

Repro: a stack-promoted `HeapOwned` local whose only reader is a new pass that calls `type_tier()`; the audit's expected failure is a release on the frame (to be run under a sanitizer when the door exists).

MISSING FACT: a single sema-side helper `tier_of(alloc_expr)` that is the only door to a tier after promotion, with `type_tier()` unreachable from the codegen and drop paths; and one sema stamp that makes `owns_ffi_string` imply `Alloca`, removing the codegen override.

**Guard**: a unit test that `tier_of` of a promoted allocation is `Stack` while `type_tier` is `Heap`, and a `compile_pass` sample that frees a stack-promoted string correctly; a watchdog or lint that rejects a call to `type_tier` on the emission path.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/promoter.rs`, `crates/0-base/axle_hir/src/ty/tier.rs`, `crates/3-codegen/axle_codegen_lower/src/stmt/var_decl.rs`, `crates/3-codegen/axle_codegen_lower/src/alloc/tier_resolver.rs`.
**Size**: S
**Source**: `.claude/audit/contract/CONTRACT_SLOT_CLASS_TIER_2026-07-13.md` (S2 F1/D1, S4 F4/D3).

### §900 — "Can this operand be duplicated, reordered or dropped?" is answered by six local deciders that accept different shapes 🟡

The question is decided in at least six places of the HIR pass region, each with its own predicate: `upsert_idiom/recognise.rs` (`is_pure`), `own_arg_temps.rs` (`is_inert`), `auto_vectorize/legality.rs` (`is_pure_bound`), `licm/invariance.rs` (`is_hoistable_init`, `contains_trapping_div_mod`, `is_hoistable_load`), beside the canonical `HirExpr::is_pure_arith_leaf` (`crates/0-base/axle_hir/src/expr/predicates.rs`). The three inliners agree because all of them use the canonical predicate; the local copies do not agree with each other. `upsert is_pure` accepts a `Cast` that `is_pure_bound` refuses, and `is_inert` accepts an `AddrOf` of a binding place that no other copy accepts. A copy narrower than the canonical one loses a rewrite; a copy widened independently would miscompile.

Repro: a loop whose bound is `(x as i64)` is vectorised or not depending on which of the two predicates answers; compare the `--emit=llvm` output of `auto_vectorize` with and without the cast.

MISSING FACT: one total classifier on `HirExpr` returning an `OperandEffect` (`Inert`, `PureArith`, `ReadOnly`, `MayTrap`, `Acts`), with an exhaustive `match` and no wildcard, and each caller asking for the level it needs.

**Guard**: a table test per `HirExprKind` family pinning each level; `#[must_use]` on the classifier; a compile break on a new variant.
**Where**: `crates/0-base/axle_hir/src/expr/predicates.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/recognise.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/legality.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/invariance.rs`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-passes.md` (fact F1, ranked consolidation 2; the F12 arity-gate inconsistency is part of it).

### §901 — `ctor_inline` decides on a pre-splice escape verdict that the post-splice run may reverse 🟡

`ctor_inline` asks whether a raising constructor's allocation escapes by running `escape::escaping_allocations` on the program before the splice (`crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/ctor_inline/mod.rs`), and `escape_analyse` then decides again after the splice (`pre_check.rs`). The splice is taken on a verdict about another program. When the two runs disagree, the release of an abandoned block on the raised edge follows the second verdict while the splice followed the first.

Repro (to be run): a raising constructor whose object is stored into a container only after the splice (the source of the escape changes its shape during the splice); `--alloc-stats` must balance and no block may be released on the raised edge while the container still names it.

MISSING FACT: a single stamp: ctor_inline's question is run through the same row as `escape_analyse` (or the verdict is stamped once, and `escape_analyse` may refine it but never reverse it).

**Guard**: a sample with a raising constructor whose container escapes only after the splice, balanced under `alloc_balanced`; an IR test that the release on the raised edge is the one the post-splice verdict names.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/ctor_inline/mod.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/escaping_allocations.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/pre_check.rs`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-passes.md` (fact F6, ranked consolidation 7; the doc marks it open and does not verify it with a sample).

### §903 — The `DefScan` write scan classifies writes by hand instead of `ExprWrite` 🟢

The relational least-fixpoint write scan `DefScan` (`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/nonneg/def_scan.rs`) classifies the writes of a body with its own match on `HirExprKind`. The shared classifier `ExprWrite` (`crates/0-base/axle_hir/src/expr/writes.rs`) names every variant with no wildcard arm, and the relational kill sets read it. Two scans over the same body can disagree on a new place kind, and nothing reports it until a proof is wrong. Found by reading; no sample.

Repro: none (structural). The divergence is a reading of the two matches.

**Guard**: an agreement test over the corpus: every local that `ExprWrite` reports as written is a definition or an exclusion in `DefScan`.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/nonneg/def_scan.rs`, `crates/0-base/axle_hir/src/expr/writes.rs`, `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/nonneg.rs:201`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-analyses.md`, C3 and Limits table.

### §904 — The `synchronized` monitor exclusion keys its sets on bare `u32` ids 🟢

`monitor_exclusion` keeps its read-only and confined sets as `HashSet<u32>` of local ids (`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/monitor_exclusion.rs:44,63,68,69,107,112`), where CONV-016 asks for the `LocalId` newtype. Found by reading; no misbehaviour known.

Repro: none. The fault would be a `u32` of another id space passed in; no such caller found.

**Guard**: the type itself (`HashSet<LocalId>`); no sample needed.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/monitor_exclusion.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-18-deciders-hir-analyses.md`, F15 and Limits table.

### §919 — The ownership decision centre's planned guards are not written, and the Counted balance has no pinned relation to the decision table 🟡

What is missing at `HEAD` (2026-11-29, by `git grep`):
- the §5.2 adapter tests (`test_release_owner_*`, `test_retention_ctor_*`, `test_hands_over_trait_call_object_sharing_agrees_with_callee_returns`, `test_field_claims_enum_field_second_holder_refused`): none of these names exists; `release_owner.rs` does not exist (the decisions live in `drop_insertion/decision/`);
- the §5.3 corpus cross-checks: `crates/2-sema/axle_sema/tests/ownership_agreement.rs` holds one test, `test_corpus_dtor_enum_teardown_equals_final_plan`; the others (`test_corpus_escape_confined_implies_receiver_not_parked`, `test_corpus_every_allocation_has_one_release_owner`, `test_corpus_codegen_unwind_free_matches_release_owner`, `test_corpus_release_owner_same_at_o0_and_o3`, `test_corpus_unwind_field_releases_match_the_decision`) are not written. `release_owner_verifier.rs` and `storage_agreement.rs` cover part of the same ground;
- the §5.4 samples (`ctor_parks_self_raises`, `conditional_move_non_let_binding`, `spawn_field_chain_argument`, `arena_ctor_raises`, `trait_call_result_shared`): none exists;
- the Counted release: the `SharingLedger` of the kernel and the refcount-balance pass do not share a verdict with the decision table's `Counted` kind, and no test pins the two to each other.

**Guard**: each named test or sample is seen red with its rule reverted; each corpus test carries a non-vacuity floor.
**Where**: `crates/2-sema/axle_sema/tests/ownership_agreement.rs`, `tests/samples/compile_pass/memory/`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/decision/`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §5.2 to §5.4; §0.G.5 item 6.

### §941 — Loop exits re-emit the unwind steps by hand instead of reading the function-exit list 🟡

Function exits read the ordered cleanup table (`ctx/cleanup/steps.rs`, the `STEPS` table), but `unwind_to_loop_edge` (`stmt/break_continue.rs`) calls the same emitters one by one with the `LoopContext` floors. The comment of `steps.rs` asks that a step added to the list be added to the loop edge at the same position, and nothing checks it. A `break` out of a `synchronized` block that holds an FFI string is the case where the order matters: the mutex must be released before the string is freed.

Repro: `synchronized(m) { let s = <ffi string>; if c { break; } }`; under `--emit=llvm` the order of `mutex unlock` and `STRING_FREE` on the break edge must match the order on the normal exit; the expected answer is that the orders match; nothing in the tree pins it.

**Guard**: an IR test in `crates/6-tools/axle_cli/tests/integration/` (on the model of `bool_store_width_ir.rs`) asserting the `mutex-unlock` then `STRING_FREE` order on the loop edge; it must be red when `unwind_to_loop_edge` reorders its calls.

**Where**: `crates/3-codegen/axle_codegen_lower/src/ctx/cleanup/steps.rs` (`steps::emit`, a floor `Bound { All, AboveSnapshot(LoopUnwindSnapshot) }`); `crates/3-codegen/axle_codegen_lower/src/stmt/break_continue.rs` (`unwind_to_loop_edge`); `ctx/emit_state.rs` (`LoopContext`).

**Size**: M

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 2).

### §943 — String-free calls are repeated in five codegen sites instead of one helper 🟢

The `RuntimeCall::new(cg, symbol::STRING_FREE).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)` pattern is copied in `stmt/cleanup.rs` (`lower_string_free`), `ctx/cleanup_chain.rs` (`free_owned_ffi_slot`), `alloc/array_free.rs` (`emit_free_string_slot`), `stmt/drop_enum.rs` and `concurrency/discard.rs`. Each copy can drift from the others on the label or the argument.

Repro: none (the copies are identical today); the drift channel is the copies themselves.

**Guard**: the emitted IR of the existing `compile_pass` samples with an owned string must stay identical, and a grep gate that finds only one `STRING_FREE` call builder.

**Where**: `crates/3-codegen/axle_codegen_lower/src/` (the five files above; one new helper `emit_string_free` beside `alloc/`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 1.1).

### §946 — `LoopShape` stamped by sema: affine, strided, random-access or generic loops 🟢

`hir_analyses/loops/loop_shape.rs` stamps only `has_outer_continue`. A shape enum stamped on every loop (`Affine | Strided | RandomAccess | Generic`) would factor the detectors of `hir_analyses/loops/loop_unroll/*`, which each re-derive the same facts. The name `LoopShape` is already taken on the codegen side (`axle_codegen_lower/src/loops/mod.rs`, `While | For | DoWhile`, the shape of the emitted CFG), so the sema stamp needs another name. Large workstream, medium value; to be assessed only after the alias and `coerce_numeric` clean-ups.

Repro: none; the cost is duplicated detection, visible in the loop-unroll detectors.

**Guard**: the existing `loop_unroll` tests keep their verdicts; a sema test per shape asserts the stamp on a representative loop.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_shape.rs`; `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/`.

**Size**: L

**Source**: `.claude/audit/proposals/codegen/codegen-transcriber-residue.md` (phase C).

### §947 — Files over the 450-line guideline in codegen are split for readability, not for a gate 🟢

No file exceeds the 450-production-line rule of CONV-017 (the `file-too-long` gate passes), so nothing is red. The plan lists sub-theme splits for `loops/range/`, `ctx/emit_state/`, `ctx/program_codegen/`, `ctx/cache_api/`, `alloc/` and `error/msg/invariants/` if time allows. Polish only.

Repro: none.

**Guard**: `axle_internal_lint --rule file-too-long` stays green; the IR of the `compile_pass` samples is unchanged by each split.

**Where**: the sub-folders named in the plan under `crates/3-codegen/axle_codegen_lower/src/`.

**Size**: M

**Source**: `.claude/audit/proposals/codegen/codegen-transcriber-residue.md` (phase D).

### §949 — `analyses_run` is an untyped bit: "not yet analysed" reads as "analysed and negative" 🟢

The bit `analyses_run` read before its pass has run is `false`, the same value as "analysed, negative". The conservatism is correct today, but the type does not carry the difference, and the same polarity on the `may_throw` side skips an exception poll. A three-valued verdict (`NotRun | Negative | Positive`) would make the distinction a type rather than a convention.

Repro: none reachable today; the hazard is the reading order of a future pass.

**Guard**: a kernel test asserting that a verdict read before its pass is `NotRun`, and the existing `may_throw` poll tests staying green.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` (the `on_ran` bit); `crates/2-sema/axle_sema_kernel/src/pass/` (the scheduler).

**Size**: S

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (I-3).

### §950 — `@vectorize` / `@unroll` still travel as a type copied through 23 files, outside the annotation engine 🟡

`axle_common::vectorize::VectorizeHint` is parsed, carried as an AST field, copied into a HIR field, read in codegen, and inferred by `loop_unroll`, in 23 files. The annotation engine resolves `@vectorize` / `@unroll` in its table, but their values do not travel through it: a new hint means a new copy in each layer.

Repro: `git grep -l VectorizeHint -- crates` lists 23 files; adding a hint field touches each one.

**Guard**: after the move, `git grep -l VectorizeHint -- crates` lists the single resolver and its readers (a named bound), with an IR test that `@unroll(4)` still sets the same unroll count.

**Where**: `crates/0-base/axle_common/src/vectorize.rs`; `crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/`; `crates/3-codegen/axle_codegen_lower/src/loops/`.

**Size**: M

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (mechanism A, `@vectorize` / `@unroll`).

### §951 — Annotation names of the statement parser are literals outside the annotation table 🟢

The loop-slot parser matches the tokens `"vectorize"` and `"unroll"` as string literals (`axle_parser/src/statements/mod.rs`, around lines 180-181), while the annotation engine resolves the same names through its `Registry` of `Spec`s (`axle_sema_kernel/src/annotation/registry.rs`). Two sources of the same names can drift: a rename in the registry leaves the parser accepting the old word.

Repro: rename the `Spec` `unroll` in the registry to `unrolled` and run a `compile_pass` sample with `@unroll(4)`: the parser still accepts the literal, the registry refuses the name at sema, and the diagnostic is a surprise rather than a single source.

**Guard**: a test asserting that every name the parser accepts is a `Spec` of the registry (one list, read from the registry), red when a name is added to the parser only.

**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`; `crates/2-sema/axle_sema_kernel/src/annotation/registry.rs`.

**Size**: S

**Source**: `.claude/audit/proposals/annotations/05-doublons.md` (§5.1).

### §952 — Compiler facts are read through dedicated fields, not through one uniform attribute access 🟡

Each compiler fact is a field of `HirFunction` or of the loop record, read by its own pattern (`matches!(f.inline_hint, …)`, `f.link_name`, `l.vectorize`). The design of report 05 §2 replaced these with one `AttrSet` and `has` / `get` helpers, migrated one field at a time (add the set, switch one reader, check equality, remove the field). That design was not built: the fields remain, and each new fact adds a field and its readers.

Repro: none; the cost is the number of sites touched per new fact (the `VectorizeHint` case, §950, is the measured instance).

**Guard**: after one migrated fact, a test that the reader gives the same answer through the set and through the field (equality before the field is removed).

**Where**: `crates/0-base/axle_hir/src/program/model/function.rs` (`HirFunction`); the readers under `crates/3-codegen/axle_codegen_lower/src/optimization/attrs/` and `loops/metadata.rs`.

**Size**: L

**Source**: `.claude/audit/proposals/annotations/05-doublons.md` (§2 and the migration note).

### §966 — The LSP lists the loop hints `vectorize` / `unroll` a second time, beside the parser's literals 🟢

The parser reads the two loop-hint words as string literals in `parse_loop_annotation`
(`crates/1-frontend/axle_parser/src/statements/mod.rs:L162-L187`), and the LSP
`@`-completion lists the same two words in its own `LOOP_HINTS` table
(`crates/6-tools/axle_lsp/src/completion/doc_tags.rs:L27-L35`). The declaration
annotations already come from one table; the loop hints do not. The missing fact is a
single list that both read: a rename on one side is seen by no test on the other.

**Guard**: `crates/6-tools/axle_lsp/tests/handlers.rs` `at_completion_proposes_doc_tags_and_annotations`, extended to require that every `LOOP_HINTS` name parses as a loop annotation.
**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`; `crates/6-tools/axle_lsp/src/completion/doc_tags.rs`.
**Size**: S.
**Source**: the annotation redesign audit, removed once its outcome lived in `axle_sema_kernel::annotation` (see git history of `.claude/audit/proposals/annotations/`).

### §967 — `AnalysesRun` still declares one hand-written bit per analysis beside the schedule table 🟢

The schedule table now orders the analyses and checks their `requires`
(`crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`), but each analysis still
needs its own field on `AnalysesRun` (`crates/0-base/axle_hir/src/program/analyses_run.rs`,
the `analyses_run!` list) and its own `mark_analysis_ran` door
(`crates/0-base/axle_hir/src/program/model/analysis_doors.rs:L302-L314`). The
missing fact is a registry in which the bit comes from the row itself, so that
adding an analysis means one row and nothing else. Repro (by reading the code, not run): a bit
declared in `analyses_run!` with no table row is never set, and `assert_analyses_ran`
reports it only in a debug build; the two lists are kept in step by hand.

**Guard**: `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` test `test_analyses_schedule_requires_are_satisfied_by_order`, extended so that every bit of `AnalysesRun` is named by one row.
**Where**: `crates/0-base/axle_hir/src/program/analyses_run.rs`; `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`.
**Size**: M.
**Source**: the annotation migration audit (phase 6, not started as written), removed with its design; see git history of `.claude/audit/proposals/annotations/`.

### §975 — Function ids and string ids are not stable across edits 🟡

Missing fact: the incremental cache needs a key that survives an edit. Today `FunctionId` is the vector length at push time, `HirNodeId` comes from one counter for the whole program, and `StringId` is a sequential index of `HirProgram::intern_string`, so removing one declaration renumbers every later id.
Static reading (not run): `hir_builder/pre_passes/preregister_ids.rs:50-67` pushes the placeholder with `push_function`; `hir_builder/ctx/snapshot.rs:34-44` mints `HirNodeId` from one counter; `axle_hir/src/program/doors.rs` interns strings sequentially.
Minimal repro to write: two programs that differ only by one removed leading function; the cache key of an untouched function must be equal in both.

**Guard**: a test that compiles the two programs and asserts equal keys for the untouched functions (to write; there is no `tests/incremental/` yet).
**Where**: `crates/0-base/axle_hir/src/ids.rs`, `crates/0-base/axle_hir/src/program/doors.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/snapshot.rs`, `crates/0-base/axle_hir/src/program/hir_program.rs`.
**Size**: M (the `DefPath` and function-local ids are the prerequisites of §15.2; the string table alone is S).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-01, B-03, B-04.

### §976 — `LowerCtx` is passed whole to every lowering function 🟡

Missing fact: a per-function query cannot borrow only its function's state, because each lowering takes `&mut LowerCtx`, which owns the whole `HirProgram`, the error sink and the naming cache. The per-function half (`fn_ctx: FunctionCtx`) is already split out; the program half is not.
Static reading (not run): `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/lower_ctx.rs:35-100` (five clusters, `fn_ctx` at line 100); no `ProgramCtx` or `ExprCtx` type exists.
Minimal repro to write: none needed for a refactor; the guard is a compile-time borrow split.

**Guard**: the existing cross-pass invariants (`crates/2-sema/axle_sema/tests/invariants.rs`) must stay green after the split; a function lowerer that takes only `ExprCtx<'f>` must fail to compile if it touches `program`.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/{lower_ctx,function_ctx,snapshot}.rs` and every lowering call site.
**Size**: L.
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-02.

### §978 — Inputs of the query system are not fingerprintable: options, handle classes, no `StableHash` 🟢

Missing fact: the cache needs `AnalyzeOptions` as a hashed input, the set of stdlib handle classes derivable per class, and a `StableHash` derive that skips spans and node ids. None exists today.
Static reading (not run): `crates/2-sema/axle_sema_lowering/src/hir_builder/api.rs:44-86` (plain `Clone` struct); `crates/0-base/axle_hir/src/program/fact_doors.rs:64` and `hir_builder/function/mod.rs:446` (the set is a `pub` field of `HirProgram`); no `StableHash` in `crates/`.
Minimal repro to write: none (a missing fact); the guard is a fingerprint test that changes one option and expects a different key.

**Guard**: a test that flips one field of `AnalyzeOptions` and asserts the fingerprint changes; a test that re-parses the same source with shifted spans and asserts the fingerprint is equal.
**Where**: `crates/2-sema/axle_sema/src/api.rs`, `crates/0-base/axle_hir/src/program/fact_doors.rs`, `crates/0-base/axle_hir/src/program/hir_program.rs`, `crates/0-base/axle_ast/` (derives).
**Size**: S for `AnalyzeOptions` and the handle set; M for the `StableHash` derive (about 50 structs).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-06, B-07, B-12.

### §979 — The driver owns process-wide and per-call state the cache would have to share 🟢

Missing fact: the cache needs one `SourceMap` that outlives a call, and one metadata input instead of a process singleton. Today `SourceMap::new()` is created per invocation, and `stdlib_metadata()` is a `static` `OnceLock`.
Static reading (not run): `crates/6-tools/axle_cli/src/pipeline/front.rs:195`, `:262`, `:283`, `:300` and `pipeline/mod.rs:401` (`SourceMap::new()`); `crates/6-tools/axle_cli/src/pipeline/mod.rs:181-182` (`static CELL: OnceLock<StdlibMetadata>`).
Minimal repro to write: none; a missing fact. The guard: a second pipeline call in the same process must see the source ids of the first (to write once the map is shared).

**Guard**: the existing `crates/6-tools/axle_cli/tests/integration/` suite stays green; a unit test asserts that two calls in one process resolve the same `SourceId` for the same file.
**Where**: `crates/0-base/axle_diagnostics/src/source.rs:85`, `crates/6-tools/axle_cli/src/pipeline/{front,mod}.rs`.
**Size**: S for both.
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-08, B-11.

### §1012 — Four cleanup mechanisms with four scopes: `defer` per block, `finally` per construction, scope destructor, arena rewind 🟡

A cleanup is written in four places with four scopes: `defer` runs at block exit, `finally` at the exit of its construction, the synthesised destructor at the exit of the owner's scope, and the arena rewind runs the destructors of the arena objects. Each is justified on its own, but a reader has four mechanisms to learn to « release something ». The review's target: one cleanup surface, one ordering rule, and one place where each release is written.

MISSING FACT: the target surface (which of the four stays a user word) and the single ordering rule across them, written in the spec before any code moves.

**Guard**: a `compile_pass` sample per mechanism that releases in the expected order (exit code pinned), and the balance of allocations (`--alloc-stats`) on the samples that mix them.
**Where**: `crates/3-codegen/axle_codegen_lower/src/exceptions/` (the `finally` lowering), `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` (the scope destructor), the arena finalizers in `crates/4-runtime/axle_runtime/src/mem/arena/`.
**Size**: M
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (X-03, §7.5)

### §1033 — Two entropy paths and two fallback states in the stdlib natives 🟡

`random.rs` (`getrandom`, then a clock-seeded xoshiro) and `uuid.rs` (`getrandom`, then a clock-seeded SplitMix behind its own global `Mutex`) each carry the draw and its weak fallback. `hash.rs` (`hashmap_random_keys`) is a third edge into `std::sys::random`, and every `Random` draw takes the global `Mutex` (a per-thread generator seeded once from the global would drop the contention). One runtime door `entropy_fill(buf) -> bool` with one fallback policy would serve all three; the UUID formatting and the xoshiro arithmetic then convert to Axle (§1037).

**Guard**: a test that forces the fallback through the one door and reads the flag.
**Where**: `crates/5-stdlib/axle_stdlib/native/numeric/random.rs`, `crates/5-stdlib/axle_stdlib/native/text/uuid.rs`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1034 — Two natives concatenate two strings 🟢

`__string_concat` (`native/text/text.rs`) and `axle_string_concat_n` (`ffi/marshal/string_concat.rs`, the `+`-chain path) do the same one-allocation join. Pick one door and delete the other; check first which symbol each call form binds.

**Guard**: the concat samples in `tests/samples/compile_pass/stdlib/text/` stay green.
**Where**: `crates/5-stdlib/axle_stdlib/native/text/text.rs`, `crates/4-runtime/axle_runtime/src/ffi/marshal/string_concat.rs`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1035 — The native `AtomicI32` / `AtomicI64` / `AtomicBoolean` methods may be reached only as a fallback 🟢

`hir_analyses::atomic_lowering` and `axle_codegen_lower/src/ops/atomic.rs` lower the stdlib atomic-cell methods to hardware atomics, while `native/concurrent/atomics.rs` (about 560 lines, boxed handles) still implements the same methods. TO CONFIRM which symbol a call binds at `-O 0` and `-O 2`; if the native is unreachable it goes, with its entries in the symbol tables.

**Guard**: an IR test that the call lowers to `atomicrmw`, then the deletion with the FFI-symbol test green.
**Where**: `crates/5-stdlib/axle_stdlib/native/concurrent/atomics.rs`, `crates/3-codegen/axle_codegen_lower/src/ops/atomic.rs`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1036 — The runtime and the natives still name `std::` for items that `core` or `alloc` hold 🟡

`core` items (`cell`, `ptr`, `mem`, `alloc::{GlobalAlloc, Layout}`, `ffi::{CStr, c_char}`, `fmt`, `sync::atomic`, `time::Duration`) and `alloc` items (`sync::Arc`, `collections::{BTreeMap, VecDeque}`, `borrow::Cow`, `ffi::CString`) are spelled through `std` in production files. The list per file and the order are in `docs/internal/runtime/migration-to-axle.md`. A mechanical change, one commit per group; it moves no binary floor alone (§757). Two mutex types coexist in the native crate (`std::sync::Mutex` in the subprocess and TLS code, the runtime's `Mutex` elsewhere), and `mem/heap/mmap_registry.rs` takes `std::sync::Mutex` on the huge-tier allocation path, where `crate::sync::Mutex` is the runtime's own rule (it drops the poison branch too). Also `std::sync::Arc` against `alloc::sync::Arc` across the runtime, `std::panic::AssertUnwindSafe` against `core::panic::AssertUnwindSafe` at the three catch boundaries, `std::collections::BTreeMap` in `native/sys/sys.rs`, and `std::collections::HashMap` with an explicit hasher in five runtime files (`hashbrown` or `BTreeMap`).

**Guard**: `axle_internal_lint` `std-in-runtime-leaf` stays green; a lint pass for the wider `std::` ban in the runtime is the ratchet (§757, batch 6).
**Where**: `crates/4-runtime/axle_runtime/src/`, `crates/5-stdlib/axle_stdlib/native/`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1037 — Rust natives that convert to Axle with no blocking feature 🟡

| Native | Axle shape | Blocker |
|---|---|---|
| `uuid.rs` canonical and hex formatting | `StringBuilder` over 16 bytes with `toHex` | none (the 16 random bytes stay native, §1033) |
| `random.rs` xoshiro core | `u64` wrapping state class | §592 for the shared generator; the arithmetic converts now |
| `text.rs` `__txtFormatDecimal`, `__stringRepeat`, `parseBool` | digit loop, doubling copy, comparison | a string build-in-place primitive for the repeat (§1040) |
| `text.rs` `parseI32/I64/U32/U64` | loop with `!` throws | checked integer arithmetic (§872, §20) |
| `system/log.rs` filter and line format | Axle module with one native write door | §592 for the level cell |
| `net/addr.rs` IPv6 group parse and format, port range check | pure Axle over `u8[]` and `StringBuilder` | none (the socket calls stay) |
| `stackfmt.rs` and `hash.rs` `FxI64Hasher` | `StringBuilder` for the non-abort path; wrapping `u64` multiply and rotate | none for the formatter; wrapping `u64` for the hash |
| `text.rs` `isBlank`, `trim*` ASCII paths | `equalsIgnoreCase` and `trim` | none (the Unicode whitespace cases stay native) |
| `regex.rs` `Pattern.matches` anchored wrapper | Axle wrapper over the one engine call | §1032 first |

What the sibling fixers convert is deleted from this table. Stays Rust, with the reason: `parseF64` and `__f64ToString` (correctly rounded, shortest round-trip), the regex engine, `handles.rs`, the context switch and the exception slot (§593).

**Guard**: the existing samples under `tests/samples/compile_pass/stdlib/` for each module; the FFI-symbol test and the stdlib metadata blob stay consistent.
**Where**: `crates/5-stdlib/axle_stdlib/native/`, `docs/internal/runtime/migration-to-axle.md`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1038 — Small hygiene left in the runtime 🟢

- `mem/arena/mod.rs`: the `debug_assert!` bounds read `u16::MAX` where `ARENA_MARK_COUNT_MASK` is the source of truth.
- `exception/slot.rs`: `axle_has_exception` and `axle_current_exception_class_id` are `unsafe extern "C" fn` yet documented as reading a thread-local only; the `unsafe` claims an obligation that does not exist, and a caller in `native/handles.rs` wraps the call in `unsafe`.
- `ffi/marshal/mod.rs` and `native/text/regex.rs` carry a module-wide `#![allow(clippy::not_unsafe_ptr_arg_deref)]` that silences the lint that names exactly the helpers taking raw pointers; each wants `unsafe fn` with a `# Safety` section.
- `ffi/ffi.rs` re-exports two arena entry points "for documentation coherence".
- `ffi/printf.rs` mixes the printf engine, interpolation and stream writers; split along the existing seam.
- `profile/registry.rs` leaks one tree per thread for the life of the process (TO CONFIRM it runs only in a profile build).
- `mem/recycle/shared_cache.rs` `teardown` and `free` say "as on the allocation side" for their SAFETY.
- `axle_tls/src/handles.rs` keys a `HashMap` of sequential ids with `RandomState` (an entropy read and SipHash per map); the runtime's seedless hasher or a `BTreeMap` is enough for keys the program does not choose.
- `native/concurrent/channels.rs` narrows an `i64` with `value as i32` on a stated invariant (every value entered as `i32`); `i32::try_from` with a typed refusal checks it at the door.
- `concurrency/stack/grow.rs` and `concurrency/inbox/park.rs` each carry an `#[allow(dead_code)]` with no stated reason (test-only items hidden from the production build, or dead).

**Guard**: `cargo clippy --workspace --all-targets -- -D warnings` and `axle_internal_lint` after each.
**Where**: the files above under `crates/4-runtime/axle_runtime/src/` and `crates/5-stdlib/axle_stdlib/native/`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1045 — Sema demands a `_new` symbol for a class it only calls static methods of 🟢

`native/numeric/math.rs` holds one zero-argument function, `__axle_stdlib_math_Math_new`, because sema calls `mangle_method(module, "Math", "new")` for every `Math.X(...)` lookup. Every other `Math` member is Axle. A static-only class needs no instance, so the demand can go and the file with it. This is the one native whose conversion needs a sema change and no language feature.

**Guard**: the `Math` samples stay green with the symbol removed, and `ffi_symbols` lists no `Math_new`.
**Where**: `crates/5-stdlib/axle_stdlib/native/numeric/math.rs`, the call to `mangle_method` in `crates/2-sema/`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1052 — `mem/arena/legacy.rs` keeps whole-pool entry points no compiled program calls 🟡

Its module doc says codegen inlines the fast path and rewinds a frame to its own mark, so nothing compiled reaches `axle_arena_allocate` or `axle_arena_reset`, yet the symbols stay in the runtime table and the ABI catalogue, and `axle_arena_allocate` bumps a cursor the fast path never reads: a Rust-side caller mixing the two allocates over live frame memory. The module is also named for history, not for what it holds.

> **To reconfirm:** every caller of `axle_arena_allocate` (the ABI catalogue and the internal role table name it; only a test in `mem/arena/mod.rs` calls it in the runtime). If none is real, delete the symbols and the `legacy_cursor` field; otherwise make it bump the cursor the fast path reads and rename the file for what it holds.

**Guard**: the arena tests green after the deletion, and the exported symbol set compared before and after.
**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/legacy.rs`, `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs`, `crates/0-base/axle_common/src/abi/symbol.rs`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1053 — A diagnostic or profile build grows without bound on a long program 🟢

`mem/stats/alloc_track.rs` never evicts a `Slot::Freed` tombstone, so its map holds every distinct address the program ever allocated; `profile/registry.rs` leaks one tree per thread for the life of the process, so a program that spawns many short-lived threads grows with each. Both are off in a normal build.

**Guard**: a test that cycles many blocks under `--alloc-stats` and bounds the map, once the tombstone is evicted on address reuse or counted past a cap.
**Where**: `crates/4-runtime/axle_runtime/src/mem/stats/alloc_track.rs`, `crates/4-runtime/axle_runtime/src/profile/registry.rs`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1054 — The text natives repeat work Axle already does, and their parse refusals are inline and unbounded 🟡

- `__txtFormatDecimal` (`text.rs`) formats an `i64` that `StringBuilder._writeI64` already formats in Axle, `i64::MIN` included; `i64ToString` can route through the builder and the native goes (the `I32_TO_STRING` / `I64_TO_STRING` ABI names stay: sema and codegen name them).
- `__txtSubstr` copies byte by byte through `byteAt` while the same file argues that per-byte access is the cost to avoid; one bulk copy through the `putStr` bridge replaces it.
- `stringFromBytes`, on invalid UTF-8, allocates a lossy `String` and then copies it into an `AxleString`: two allocations where the sibling raw door builds once.
- `parseI32/I64/U32/U64/F64/Bool` each build their refusal with an inline `format!("parseX({:?}): ..")`: seven copies of one shape outside the message factories, and the message embeds the whole input, so the exception grows with a 10 MB string. One factory with a bounded echo replaces them.

**Guard**: `i64::MIN` through both decimal paths gives one text; a perf sample on a long `substring`; `parseI32` of a 10 MB string raises a message of bounded size (red before the fix).
**Where**: `crates/5-stdlib/axle_stdlib/native/text/text.rs`, `crates/5-stdlib/axle_stdlib/axle/text/text.axle`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1064 — Runtime hygiene, third pass 🟢

- `distribute/injector/route.rs` reads `queued` relaxed in the take path: the bound rests on a lock re-check, not on the atomic (to confirm on ARM).
- `frame_pool` `bucket` and `bucket_or_default` scan twice: one position lookup.
- `axle_mutex_destroy` (`synchronized/entries.rs`) has an unreachable body: delete it with its ABI row.
- `reserve_aligned_span` (`mapping_move.rs`) and `mmap_aligned` (`memory.rs`) are one over-map and trim sequence written twice with different overflow checks (`checked_add` against `saturating_add`); `mmap_registry` `record` checks its boundary with `debug_assert` only and recovers from poison.
- The exception registry, the alloc tracker maps and the profile tree are the last `std` collections in the runtime (`alloc` `BTreeMap` or a crate table removes `std`); `axle_register_exception_class` has only test callers.
- Safe `pub extern "C" fn`s that dereference raw pointers (`fs_shims/abi.rs`, `process_args/abi.rs`, `marshal/*.rs`, `mem/arena/finalizers.rs`) become `unsafe extern "C"` and the `not_unsafe_ptr_arg_deref` allows go (ABI unchanged); `platform::modify` and `delete` in the reactor are safe fns over `borrow_raw` where only `add` is unsafe.
- `pub mod test_support` ships in the production staticlib: gate it. `printf` has twelve one-line wrappers from one macro and a dead `pub use` in `ffi/ffi.rs`.
- The `std-in-runtime-leaf` lint pass could cover the core-equivalent `std` paths (the ratchet of §1036).

**Guard**: `cargo clippy --workspace --all-targets -- -D warnings`, `axle_internal_lint`, and the exported symbol set compared before and after.
**Where**: `crates/4-runtime/axle_runtime/src/`, `crates/4-runtime/axle_reactor/src/`, `crates/7-dev/axle_internal_lint/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1065 — Dead surface and doubled rules in the stdlib `.axle` files 🟢

- `strByteLen` is imported and unused in `core/bytes`, `core/checks`, `io/path`, `text/{encoding,escape,json,url,uuid,version}`; remove with a compile, since an import can be what pulls a module into the build graph.
- No stdlib caller binds `libc_strlen`, `libc_strcmp`, `libc_strncmp`, `libc_memcmp`, `libc_calloc`, `libc_realloc` (`ffi/libc/mem.axle`), `envSet` / `envUnset` with their `ENV_WRITE_*` codes, or libm `fmod`; `strlen` is bound twice (pointer and string).
- `putUtf8` accepts surrogates and values above U+10FFFF; `utf8Valid` has no direct sample; `nextPowerOfTwo` above `2^30` / `2^62` answers a value below `x` (documented in `core.md`).
- `HashSet.remove` always tombstones where `HashMap.remove` picks empty when no probe runs through: two doors for one rule; `h >> 7` is a literal in `hashmap.axle` and `H2_SHIFT` in `hashset.axle`.
- Fixtures shipped in the stdlib (`OptionalCell` in `util.axle`, `DefaultRankable` with an `i32` `handle` in `lang.axle`) belong in tests.
- A native `release` has no generation check, so a second `__release` of one handle is a use-after-free (the doc says compiler-bug-only; §1030 holds the fix).
- A pop followed by an add on an owned-element `ArrayList` may release the popped reference twice; unproven, repro first with `ArrayList<Shared<Guard>>`.
- Two decisions with no code yet: `Process.close()` and a `close` that declares `IOException`, and whether `net` `InetAddress` becomes a field-only class with static factories.

**Guard**: the stdlib samples stay green after each removal; `ffi_symbols` and the metadata blob stay consistent.
**Where**: `crates/5-stdlib/axle_stdlib/axle/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1069 — The sema kernel's doors lean on a precondition the caller keeps, or truncate an id 🟡

Each of these is correct today only because the one caller does the right thing first:

- `relational/zone.rs` `scale_bound` does not forget its target. A stale `base − target ≤ −5` survives with `k = 0` and claims `target ≥ base + 5` for the new value. The sema caller (`hir_analyses/bounds/relational/dataflow/flow.rs`) runs `forget_keys` before `close_products`.
- `induction/span.rs` `admit` documents "an iteration count below `2^64`" and receives no trip count; the premise is held by the caller.
- `graph/dominators.rs`, `graph/dominance/{frontier,loops}.rs` mint `BlockId` with `x as u32`: a silent truncation above `u32::MAX` blocks.
- `ownership/backing.rs` `repoint` onto the same backing appends the name last, so the member order, which picks the successor in `ledger/write.rs`, changes after a no-op repoint.
- `ownership/exits/leave.rs` `run_order` answers an empty release list for a range the stack does not hold: a release goes missing, never a double free.
- `dataflow/mod.rs` `reaches_self` allocates a set per start node (`O(V·(V+E))`).

**Guard**: `scale_bound` with a stale edge then `k = 0` (the target bound is `0`); `admit` with `trips = 2^64 + 1` refuses; `BlockId::from_index(u32::MAX as usize + 1)` is `None`; `members` order `[a, b]` unchanged after `repoint(a, a)`; `run_order` over a missing range fails a `debug_assert` and its test.
**Where**: `crates/2-sema/axle_sema_kernel/src/` (the files named above).
**Docs**: `docs/internal/overview/kernels/induction.md` (the wrap argument), `docs/internal/overview/kernels/ownership.md`.
**Size**: M

### §1070 — Doors of the LLVM kernel accept what they cannot prove 🟡

- `builder/values/consts.rs` `const_of_kind` wraps an out-of-window literal where `const_exact` refuses (`const_of_kind(I8, 300)` answers `44`); the callers in `axle_codegen` would take a `Result`.
- `redirect.rs` `decide_redirect` sees a function or a global named like its target, not an alias: LLVM renames the new declaration and the redirect reports success under a name nobody asked for. The pinned inkwell exposes no alias lookup, so the probe is a raw FFI call inside the kernel.
- `target.rs` `ensure_backends_for` hard-codes the x86 and AArch64 backends; a third `Arch` needs its inkwell feature as well, and an exhaustive `match` over `Arch::ALL` is the guard to write when it lands.
- `link_needed.rs` closes its shim status `match` with a wildcard that reports an unknown status as a link error carrying the shim's message.
- `passes.rs` `names_verifying_instcombine` guesses at LLVM's pipeline grammar by substring: a typed pass spec built by the caller would make it a value.
- `builder/values/consts.rs` `const_array` / `const_array_of` and `type_family.rs` `Types::const_array` are two `Option` doors to one fold with no `#[must_use]`.
- `passes.rs` `cleanup_function_passes` is `#[macro_export]`, a second door at the crate root.
- Tests: the `emit.rs` assertion `timings.write > Duration::ZERO` depends on the clock's resolution and the `units.rs` ordering test depends on sleeps; both flake under load. `labels/testing.rs` exports `LL_TEST_*` from production labels, and `first_line_where` / `internal_messages` / `bool_lit` / `thunk_body` / `emit_message` / `block_text` are copied across `*_tests.rs`.

**Guard**: `const_of_kind(I8, 300)` is `Err`; `@counted_alloc = alias …` then `redirect_symbol(m, "alloc", "counted_alloc")` is `TargetExists`; every `Arch::ALL` triple builds a machine.
**Where**: `crates/3-codegen/axle_codegen_llvm_kernel/src/` (the files named above).
**Size**: M

### §1071 — Codegen lowerers answer a quiet default where a refusal is due 🟡

- `axle_codegen_lower/src/expr/rtti.rs`: an `is` test whose `accept_set` is empty folds to `false` with no diagnostic. Right only if the implementer table is complete for every unit; a trait implemented by a class registered in another module's table would test false and skip a dispatch. Sema should stamp the implementer set, or an empty set on a trait with implementers is an internal error.
- `axle_codegen_lower/src/read/class/layout.rs` `field_count` and `types/rtti_tag.rs`: an unknown `TypeId` reads as a class of zero fields (`layout_tests.rs` pins the zero). `Result` at the door.
- `axle_codegen_lower/src/exit/failure.rs` `given_failure_record` maps any `nth_param` failure to "tagged return is not a pair", discarding the kernel's detail; propagate with `?`.
- `axle_codegen_lower/src/functions/declare.rs` `native_declaration` looks the bare name up, so a third native binding that repeats the second one's signature declares `name.2` again.
- `axle_codegen_lower/src/functions/bind_params.rs` checks the slot count with a `debug_assert_eq!`; a release build ignores extra slots.
- `axle_codegen_lower/src/expr/calls.rs` and `expr/trait_dispatch.rs` each carry the "callee returned void but HIR expected a value" refusal: two doors for one boundary.
- `units.rs` `BodySelection::role` answers `Absent` for an index past a `Selected` plan: a stale plan surfaces only as an undefined symbol at link time.
- `axle_codegen_lower/src/concurrency/spawn.rs` raises the co-owned counts before the argument block and the thunk are built; an error after the raise leaves them raised (compile-time only, no binary results).
- Codegen messages render a type with `{:?}` (`error/msg/builtin.rs`, `cast.rs`, `invariants/hir_contract.rs`, `invariants/memory.rs`), leaking `HirType` debug text; the factories need the type table to call `pretty_type`. `DOWNCAST_NEEDS_RTTI` and `VECTOR_BUILTIN_UNSUPPORTED_OP` carry temporal wording ("until the RTTI feature lands", "not yet lowered") in a text a user can reach: wording and CHANGELOG decision.

**Guard**: `layout_tests.rs` flips its zero-field expectation to an `Err`; a tagged function whose trailing failure parameter is missing reports the kernel's detail; an IR-text test counting the `declare` lines of a three-binding native; a cross-module trait `is` sample (`compile_pass`) whose implementer lives in a second module.
**Where**: `crates/3-codegen/axle_codegen/src/` (the files named above).
**Size**: M

### §1075 — Sema doors that answer a quiet default, a second spelling, or a hole nobody pins 🟡

- `hir_analyses/effects/tail_call.rs` `args_are_by_value_scalar` inspects arguments only; the day an aggregate return is planned through `sret`, the tail marker needs a result-type check. Guard: `test_tail_call_aggregate_return_is_not_tagged`.
- `stmt/release_slot.rs` stamps `synthesised_in_bounds` on a user index with an unknown length source. It wants an `unchecked_by_contract` stamp reason (a serialisable `axle_hir` stamp: schema-version bump) and a line in `docs/internal/sema/checks/unsafe-gate.md`.
- `hir_builder/expr/dispatch/concurrency.rs` `flag_borrowed_caller_locals` misses a local that aliases a borrow; only `hir_checks/ownership/launch_borrow.rs` refuses `let r = &x; spawn f(r);`. Guard: a unit test with the checks door disabled.
- Three arity gates for the inliners: `factory_inline/shape.rs` and `inline_trivial/mod.rs` accept a call with more arguments than the callee's arity (`<`), `ctor_inline` refuses it (`!=`). Guard: a hand-built factory of arity 1 called with 2 arguments is refused.
- `hir_builder/stdlib_class/instantiate/subst.rs` `substitute` returns `HirType::Error` silently for a `TypeParam` past the arguments in a release build. Guard: a unit test with arguments shorter than the index asserting a diagnostic.
- `hir_checks/ownership/flow/field_chain.rs` leaves a field chain deeper than `MAX_FIELD_CHAIN` uncharged: a write through a depth-5 chain cannot conflict with a live borrow of its outer object. Documented, but no sample pins it. Guard: `compile_fail` `ownership/field_chain_depth5_write.axle` once the bound is raised or an explicit refusal chosen.
- `pipeline/checks_schedule.rs` switches `shared_trait_call` and `shared_trait_destroy`, two `Lower` rows, off for the stdlib build. Confirm the stdlib build never hands a `DropTraitObject` to codegen unlowered; if it can, both rows are mandatory in both builds.
- `hir_builder/pre_passes/mod.rs` `reg_fn`: after an E0003 clash with an import, the reserved function that `on_function` pushed stays in `program.functions`, where partial analysis (the LSP) can read it as real. Guard: a unit test asserting no function named after the import survives.
- `hir_checks/main_present.rs` builds its E0001 at byte 0 of the first file; in a multi-file project the span names the wrong file (to reconfirm on a project with no `main`).
- `hir_checks/exceptions/exception_check.rs` `check_trait_method_throws` skips a trait method index past the table without a word.
- `signed_range_of` is also used for unsigned types: rename `int_range_of`.
- Bare `u32` where a newtype belongs: `escape/seal.rs` (an `as u32` and a silent `None` on an edge), `drop_insertion/ledger/release_order.rs` (`len() as u32 + 1`), the match-exhaustiveness and lambda-capture indices.

**Guard**: the one named on each line.
**Where**: `crates/2-sema/axle_sema/src/` (the files named above).
**Size**: M

### §1106 — Findings of the `main..dev` review that are not yet closed 🟡

- The `axle_internal_lint` scopes (`passes/scope.rs`) do not list `axle_hir_facts` among the sema crates, so a rule scoped to sema never reads it. Guard: a fixture placed under that crate that a sema-scoped rule must reject.
- `error/msg/{builtin,cast,exception}.rs` of `axle_codegen_lower` render a type with `{:?}` (CONV-009). Guard: the `diag-message-inline` rule, once the three files are inside its subject.
- CONV-001 leads read from the diff, not yet triaged into "a fact to stamp in sema" or "planning that belongs to the driver": `ops/arith.rs` `is_determined_by_operands`, `units.rs` `is_replicated`, `types/array_storage.rs`, `types/nullable.rs`, `mem/index/gep.rs`, `tbaa/tree.rs`, `loops/range/latch.rs` (the no-overflow proof). Guard: `hir-fact-call-in-codegen` over each, or the stamp.
- `mod.rs` files holding logic rather than wiring (CONV-019): the kernel's `builder/mod.rs` (`FnBuilder` and its private fields, read by every sibling door) and `annotate/metadata/mod.rs`. Splitting moves a struct whose fields the siblings reach, so each field's visibility has to be settled first; needs a build.
- `read/class/hierarchy.rs` `has_subclass` walks `hir.types` for an exception because `ClassFacts` (`axle_hir/src/program/facts/class_facts.rs`) exists only on `Class`: a derived fact decided in codegen. Fix: stamp the descendants of an exception in sema, `has_subclass` reads the stamp. Guard: a compile_pass sample whose exception hierarchy changes the emitted catch, seen red without the stamp.
- `axle_codegen_core/src/scoped_cache.rs` `BlockScoped<C>(pub C)` and `FnScoped<C>(pub C)` are tuple structs read through `.0` (CONV-043) and built positionally at some twenty sites of `axle_codegen_lower/src/ctx/cache/`. Name the field and build with the literal; needs a build to catch a missed site.
- The kernel's `machine/target.rs` holds six subjects (machine cache, host CPU, backends, relocation model, data layout); `Global`, `Function` and `Repr` have their methods spread over `symbol.rs`, `ir_module.rs`, `gep.rs`, `memory.rs`. One file per subject / per type.
- Folders that mix sub-subjects, to split along the language taxonomy once a build can follow the path changes: `concurrency/` (launch, join, coroutine, await), `expr/` (match, cast, call), `optimization/intrinsics/` (fast-math, `@llvm.*` intrinsics, inline memcpy), `state/` against `ctx/`, `runtime/synchronized.rs` into `concurrency/`, `read/layout.rs` renamed `enum_layout.rs`, `ops/cmp.rs` + `ops/cmp/` and `axle_codegen/src/tests.rs` + `tests/` into the `mod.rs` form.
- `stmt/cleanup.rs` `lower_close_stdlib_handle` forges a `HirCallExpr` with `CallEffect::default()` for the teardown call. Fix: carry the teardown's effect on `HirStmtKind::CloseStdlibHandle` (a stamped field, so a `CURRENT_SCHEMA_VERSION` bump with its `METADATA_VERSIONS.md` entry). Guard: an IR-lock of a scope exit closing a handle whose teardown throws.
- `axle_codegen_lower::error::msg` is `pub` though no crate outside the lowering reads it; narrowing it needs a build to see which items become dead under `-D warnings`.
- A class that lists a generic trait bare (`class C : Sub` over `trait Sub<T> : Source<T>`) binds no argument, so the slot naming `T` is accepted unexamined (`TraitBinding::admits` returns `true` on an unbound parameter). Guard: a compile_fail sample of the class with a wrong `pull`, once the bare clause is refused or bound.
- A supertrait clause with the wrong number of arguments (`trait Sub<T> : Source<T, T>`) is recorded as an edge but `edge_arity` reports only class-owned edges, so it is never diagnosed and `closure_args_of` binds the wrong slots. Guard: a compile_fail sample of that trait, expecting the arity error.
- `HirProgram::serves_trait_application` compares a trait reference with its own arguments only and does not follow the supertrait edges that `closure_args_of` follows. Guard: a compile_pass sample passing a `Relay<i32>` where a `Source<i32>` is expected.

**Where**: the files named on each line.
**Size**: M
