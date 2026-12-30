# Report 4b (hostile review, slice 4, second pass, read only)

Scope of this pass: only what the branch wrote or changed, checked against base `068a26272b`. Findings that already existed at base sit in the last section, one line each. `report-4.md` is not repeated here.

Coverage, stated plainly: 722 production files in the slice are touched by the branch (`branch-files-4.txt`). I did not read them all. The split is below under "Files". Findery: 29 searches and 6 `duplicates` calls in this pass (35 calls), plus 8 in pass 1. Git: read-only commands only (`diff`, `blame`, `merge-base`, `log`, `grep`).

---

### 1. The put/add/grow engine is written twice in .axle, and the branch edited both copies in lockstep
- Where: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`put` 175-260, `__insertRaw`, new `__firstEmpty` ~290-305, `__grow` ~348, `__rehashInto` ~364) and `crates/5-stdlib/axle_stdlib/axle/collections/hashset.axle` (`add` 163, `__firstEmpty` 273, `__grow` 307, `__rehashInto` 322)
- What is rotten: the branch moved the load-factor check after the probe and added `__firstEmpty` plus `__grow` in both files. The two copies are kept in step by hand, with no shared source. The 16-lane SIMD probe loop appears in both files and is also copied in other methods (ledger §960 already says "copied in seven methods"; that part predates the branch). The branch made the duplicated part larger, not smaller.
- Why it will hurt: the next change to the probe order (the S2 fix, a new tombstone rule, a new growth limit) has to be made in two .axle files and a test that pins the answer in both. A missed copy gives a set and a map that disagree on overwrite and growth, and no diagnostic says which one is right.
- Do this instead: one generic table engine in the stdlib, `class OpenTable<K>` holding `meta`, `cap`, `mask`, `len`, `tombstones` and the probe, grow and rehash methods; `HashMap` and `HashSet` hold one and forward. If the language cannot yet express that for the element arrays, keep the one copy in the file that owns the richer type and name the other as a generated copy in the stdlib build. Until then, a test that compares `put` and `add` growth on the same key sequence.
- Kind: DUPLICATE. Size: OWN COMMIT (touches the stdlib surface; also needs the ledger §960 entry updated when it lands).
- Checked: `git diff 068a26272b -- hashmap.axle` (put, grow, firstEmpty hunks); `git grep -n "__firstEmpty\|__grow\|__rehashInto" hashset.axle`; findery `duplicates` on `crates/5-stdlib/**` (no hit on the .axle files because the index does not chunk them as code; the copies were found by grep). Certainty 90%.

### 2. The new CONV-041 ratchet blesses 192 violations in `axle_sema_passes` and counts names it cannot see
- Where: `crates/7-dev/axle_internal_lint/src/passes/hir_shape_free_fn_in_sema.rs:36` (`SHAPES`, 13 names), `:59-80` (`CEILINGS`, `axle_sema_passes: 192`, `axle_sema_facts: 19`, `axle_sema_lowering: 39`, `axle_sema_core: 5`), `:182` (`shape_questions`)
- What is rotten: the file is new on the branch. It enforces CONV-041 by counting free functions that take only HIR shapes, and the ceiling is the count at the moment the gate landed. So the gate is green on 262 known violations of the rule it enforces, and it guards no name. The shape list is hard-coded: a new HIR type, for example `HirLocalSlot`, is not counted, and the count quietly misses it. The `below` finding tells the author to lower the row, but nothing says which function to move.
- Why it will hurt: the ratchet is only useful if a violating function cannot be replaced by a new one of the same count. Moving one function out and adding another keeps the count, and the gate stays green. The hard-coded `SHAPES` is the same kind of list as the lint tables in `confine/table.rs`, which the CONV-039 spirit says to derive from source.
- Do this instead: derive `SHAPES` from `axle_hir`'s own type names (a generated list, or a `#[derive]` marker on the `Hir*` types that the lint reads); keep the ceiling but record the names of the counted functions in a checked-in list, so the gate fails on a name it has not seen, not only on a count.
- Kind: LAYER (the rule is a count, not a placement check). Size: OWN COMMIT.
- Checked: the whole file read by hunk (lines 1-60, 112-181); the ceilings are in a file added by the branch (0 deletions). Certainty 80%.

### 3. A second n-way tag engine (`TagRoutes`) sits beside `TagSwitch` in the same folder
- Where: `crates/3-codegen/axle_codegen_llvm_kernel/src/regions/tag_routes.rs` (new, 50 lines), `regions/tag_switch.rs`, `regions/mod.rs:24-25`; consumer `crates/3-codegen/axle_codegen_lowering/src/exceptions/dispatch.rs:82-114` (`route_to_handlers`)
- What is rotten: both are "branch on an integer tag, emit one `switch`". `TagSwitch` appends a block per tag; `TagRoutes` routes tags to blocks the caller already holds. The file's own doc says so and names the difference. But the difference is one question (where the target block comes from), and the answer is a parameter, not a second engine. `route_unless_taken` scans the whole route list for each new route (O(n) per route, O(n²) per catch), and that is the only thing that stops a duplicate `switch` case. The duplicate-case rule is now written in one place and the case-builder in the other.
- Why it will hurt: a fix to the `switch` plumbing (the predecessor block, a missing default, a width check) must be made in two places. The `#[must_use]` on `TagRoutes` is the only guard that a half-built switch is caught, and `TagSwitch` has none.
- Do this instead: `TagSwitch::open` takes its per-tag targets as either "append" or "given", or `TagSwitch` gains `route_to_existing(value, block)` and the dispatch lowerer uses it. Keep the first-wins rule in `TagSwitch` and drop the linear scan (a `HashSet` of the case constants, or the constants deduplicated by the caller).
- Kind: DUPLICATE / LAYER. Size: OWN COMMIT.
- Checked: `tag_routes.rs` read in full, `tag_switch.rs` header and `close`, `dispatch.rs` diff (the old `emit_clause_tests` removed, `route_to_handlers` added); no leftover `ll_try_dispatch_next` or `match_any_id` (git grep empty). Behaviour looks equivalent (first clause wins per class). Certainty 70% on the duplication, 90% on the scan.

### 4. A 1143-character tool description sits in one string literal, in a file the branch added to
- Where: `crates/7-dev/axle_mcp/src/tools/mod.rs:183` (`axle_own` description); also `:171`-`:191` `axle_grep` props
- What is rotten: the `axle_own` description is one physical line of 1143 characters, with no `\` continuation and no `concat!`. It is the longest line the branch adds to production Rust (the next is 171 characters, in `vector_builtins/mod.rs`). Nobody can read a diff of it, and a reviewer cannot tell where the text ends.
- Why it will hurt: a wording change is a diff of one line that reads as a full rewrite; a stray quote breaks the build far from its cause.
- Do this instead: a `const OWN_DESCRIPTION: &str = concat!(...)` with one sentence per line, beside `list_json`, or a `.md` file included with `include_str!` if the text is meant to be read as prose. Also split `axle_facts` (`tools/mod.rs` ~line 150, one 300-character description) the same way.
- Kind: UNREADABLE. Size: FIXUP (text only, no behaviour change; the tool text is pinned by `crates/7-dev/axle_mcp/tests/tools.rs`, check the pinned substring still matches after the split).
- Checked: branch-added lines longer than 105 characters across the slice (awk over `git diff -U0 068a26272b`), `sed -n 183p` and `fold` of the line. Certainty 100% on the length.

### 5. The ledger still lists §958 as open after the branch fixed it
- Where: `.claude/roadmap/perf.md:147` (`| 958 | The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing | 🟡 |`); the fix is in `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`put` probes first; `__grow` only for a new key) with the regression `crates/6-tools/axle_cli/tests/integration/collection_growth_alloc.rs:40-54`
- What is rotten: CLAUDE.md rule 9 says a fixed entry is deleted, not marked done. The entry is still there, and `docs/internal/stdlib/collections.md:182` already describes the new behaviour ("the test runs once the probe has found the key absent, so an overwrite never rehashes"). The page is right and the ledger is stale in the same branch.
- Why it will hurt: the next audit reads §958 as open, and reopens the work or re-fixes it.
- Do this instead: delete the row from `perf.md` in the same commit as the `put` change (the commit that moved the load check), and do not leave `§958` in the audit file's "Not started" table as a live claim (the audit file itself is dated and stays).
- Kind: DOC (process). Size: FIXUP (the row goes into the commit that fixes `put`).
- Checked: `git grep -n "958"` in `.claude/roadmap`; the page paragraph (lines 180-184); the test name. Certainty 95%.

### 6. The codegen README's phase diagram puts verification after the passes; the code verifies before them and again after
- Where: `docs/internal/codegen/README.md` (the "Phases" diagram, `binary/object/ (verify, then write)`), `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs:180-226` (`fold_foreign_code`, then `verify_module`), `compiler/emit.rs:40-42` (`prepare_user_module` then `run_passes`), `binary/object/machine.rs:45` (`verify_and_write`)
- What is rotten: the diagram says "fold, then the pass pipeline, then verify, then write". The code folds, verifies (`pipeline.rs:226`), runs the passes (`emit.rs:42`), and verifies again in `verify_and_write`. So the module is verified twice on the production path, once of an unoptimised module, and the page names only the second check.
- Why it will hurt: a reader who believes the page will think the pass pipeline's output is verified once, at the end, and will not look for the first check when a verifier error appears "before the passes". The double verify is also a cost on large programs; nobody has measured it.
- Do this instead: either drop the first `verify_module` if the final verify covers the same module (check the error message path first), or make the diagram show both and say why the early one exists (it is the one that names the module before a pass can hide the cause). Fix the diagram either way.
- Kind: DOC, with a possible LAYER/duplicate (double verify). Size: FIXUP for the diagram; OWN COMMIT if the verify is removed.
- Checked: pipeline.rs 150-226, emit.rs 34-44, machine.rs 40-55. Not checked: whether the double verify is new on the branch (see base list). Certainty 75%.

### 7. A new branch file puts a wildcard arm on `HirExprKind` in sema, the rule CLAUDE.md §1.5 forbids
- Where: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/discarded_value.rs:36-43` (`DiscardedValue::of`, `_ => Self::ReadsItsParts(expr)`); the file is new on the branch (119 insertions, blamed to `1d15dfb442`, which is on the branch, not at base)
- What is rotten: `DiscardedValue::of` names three `HirExprKind` variants and sends every other kind to `ReadsItsParts`. Adding an expression variant that holds a block (a future `Loop` expression) would land in `ReadsItsParts` silently, and the drop walk would read a block it never enters. CLAUDE.md §1.5: "no `_ =>` arm on HIR dispatch". This sits outside my slice (`hir_passes/memory` is another reviewer's), reported because I saw it while checking the slice's wildcards.
- Why it will hurt: an omitted-variant bug in the drop walk is a leak or a double free with no compile error.
- Do this instead: name the other variants in one arm `Self::ReadsItsParts(expr)`, as `walk_expr.rs` does for its exhaustive walk. Compile-time exhaustiveness then does the work.
- Kind: BUG-risk / LAYER. Size: FIXUP.
- Checked: `git blame` on lines 30-60; `git merge-base --is-ancestor 1d15dfb 068a26272b` (not an ancestor, so the file is branch-new); the `_ =>` list from the added-line scan. Certainty 85% on the rule break; 40% that a current variant is mishandled (I did not check each HirExprKind).

### 8. `float_mode.rs` says "none included" where the rule means "zero included"
- Where: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/float_mode.rs` (`can_repeat` doc, "any number of times, none included")
- What is rotten: "none included" can be read as "the argument is never evaluated", which is the opposite of the rule. The rule is "every argument may be evaluated any number of times, zero included". The wording is what a reader has to decode.
- Kind: WORDING. Size: FIXUP.
- Checked: lines 1-60 read; the test `test_admits_...` at 140. Certainty 70%.

### 9. The `reassigned_in` doc was rewritten by the branch and the new wording is correct (no finding)
- Where: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/domain/terms.rs:105-118`
- Verified: the old text said "Axle permits reassigning a non-`mut` param". `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/lvalue.rs:66-72` refuses a store to a non-mutable parameter with `parameter_reassignment`. The branch's new text ("a `mut` parameter may be rebound") is right. Recorded so nobody "fixes" it back.

### 10. `Term`, `Place`, `Mutated` and `stable_place` are typed ids now, and the branch did this right (no finding)
- Where: `terms.rs` (Local/Param use `LocalId`/`ParamId`, fields use `FieldIndex`), `loops/loop_bounds_hoist/writes.rs`, `places.rs`
- Verified: no bare `u32` remains in these enums; `Binding` replaces `RootBinding` throughout the branch diff I read. The `stable_place` doc ("refused at every level") and its test ("the handle itself, read bare, is a place") agree once one reads that the closure tests the object holding the field, not the outermost handle.

---

## Files

Read in full (this pass): `loops/loop_bounds_hoist/places.rs` (135 lines), `loops/loop_bounds_hoist/writes.rs` (132), `regions/tag_routes.rs` (50), `coro/future_word.rs` (49), `hir_passes/dispatch/float_mode.rs` lines 1-60 (of 174, rest by findery), `axle_internal_lint/src/passes/hir_shape_free_fn_in_sema.rs` (222; the rule body and ceilings read, the rest is `shape_questions` and tests by grep).

Read by hunk (`git diff -U1/-U2 068a26272b`): `bounds/relational/domain/terms.rs`, `effects/termination/walker.rs` (the removed dtor/enum edges), `exceptions/dispatch.rs`, `hashmap.axle` (put, grow, probe), `hashset.axle` (grep for `__firstEmpty`, `__grow`, `break`), `stmt/drop_enum.rs` (from pass 1), `bounds/range/eval.rs` (the match arm list and the Match arm 231-262), `axle_mcp/src/tools/mod.rs` (long-line scan).

Grep and awk only (no hunk read): every production file in the slice for `unwrap`, `panic!`, `unreachable!`, `Span::dummy`, `TypeId::new(0)` added on the branch (all hits are in `#[cfg(test)]` modules: checked by line number against `cfg(test)`), every branch-added `_ =>` arm (most are on `Option`/`HirType`, not HIR dispatch; the `HirExprKind` ones are item 7 and `beyond_use.rs:109`, a `(HirStmtKind, BareReturn)` tuple match with a default walk, not checked further), branch-added lines over 105 characters, long-function scan (`eval.rs` 365 lines, `build.rs prediscover_stdlib_classes` 329, `metadata.rs build_stdlib_metadata` 305, `axle_cli main` 304: all three non-eval ones I did not open).

Findery only (no file opened): `bounds/relational/**` (graph, fault_lower, interproc, invariant), `effects/**` (tail_call, may_throw, cold_fn), `layout/field_inline/**`, `idioms/array_idioms`, `idioms/realloc_idiom`, `idioms/upsert_idiom`, `loops/self_tail_call`, `loops/licm`, `numeric`, `redundancy`, `codegen/exceptions/*`, `codegen/concurrency/launch/*` (thunk, spawn), `codegen/alloc/refcount/*`, `codegen/read/layout`, `codegen/builtins/{hash,cmp3,sortkey}` (pass 1), `runtime ffi/marshal` (pass 1 for the `AxleString::build` test lines), `runtime concurrency/coro/primitive_wait.rs`, `stdlib axle_tls/src/stream.rs`, `axle_cli build_cache.rs`, `axle_mcp introspect/own.rs`, `axle_internal_lint scope.rs, bare_id.rs`, `codegen_kernel/dense_map.rs`.

Not opened at all: the other ~600 branch-changed production files, the `docs/internal` pages (only `codegen/README.md` read, plus one mechanical identifier check of eight changed pages: `sema/analyses/effects/may-throw.md`, `memory/runtime/synthesised-destructors.md`, `memory/tiers/shared-refcount.md`, `stdlib/net.md`, `codegen/README.md`, `sema/transforms/drop-insertion/drop-flags.md`, `sema/transforms/drop-insertion/elements.md`, `sema/lowering/stdlib-class-synthesis.md`; that check was a substring test and proves almost nothing, so it does not count as a sentence-by-sentence check). The ten-page sentence check the coordinator asked for was NOT done.

---

## Base faults (present at 068a26272b, not caused by the branch; one line each)

- Two CFG walkers in the bounds analysis re-spell the same traversal: `bounds/bounds_redundancy/scan.rs` (`record_exits` 145, `open_loop` 362, `spine` in `spine.rs:23`) and `bounds/relational/graph/cfg.rs` (`record_exits` 207), `cfg/expr.rs` (`spine` 30, `spine_lvalue` 160), `cfg/wire.rs` (`open_loop` 64). Neither file is touched by the branch.
- `TraitRows::of(program)` is rebuilt at 18 production call sites; the count is 18 at base too (ledger perf §186 already names it).
- `hir_analyses/bounds/range/eval.rs` `eval` is one 365-line match with inline bodies for Match, Compound and IncDec; the branch edited about 40 of its lines and left the shape.
- The SIMD probe loop is copied in several HashMap and HashSet methods (ledger §960).
- `ResultDrop::from_abi` and `SlotDrop::from_abi` are two decoders of the same discriminants in the runtime (rev10 3b#10).
- Test helpers duplicated across codegen test modules (`int_lit` x5, `module_ir` x6, `cell_destructor` x3, `param_expr`/`param_ref` x6); the `test_support.rs` module exists and is not used by them.
- `journalled` and `program_of` copies across `effects/*/journal_tests.rs` (5 and 2 copies).
- `loops/licm/invariance.rs` has three near-identical `HirVisit` impls (`Collector`, `ExprWrites`, `ExternalCheck`).
- `ffi/marshal` and `axle_tls` tests use `unreachable!`/`panic!` in test bodies only (checked by line number; not a fault).

## Searches

Findery, pass 2 (29 searches, 6 duplicates): `Place read_through shared`, `relational Term typed ids`, `loop hoist precheck`, `TagRoutes vs TagSwitch` (usage, similar), `catch clause dispatch` (flow), `DiscardedValue wildcard`, `ReleasedBodies release edges` (usage), `HashMap put grow` (review), `HashSet put divergence` (divergence), `FutureWord` (usage), `ratchet CEILINGS` (docs), `tool description long literal` (code), `float mode refuse inline` (similar), `refuses a borrowed parameter` (similar), `null guard MaybeNull` (usage), `field_slots permutation` (similar), `is_user_enum` (usage), `tail call verdict` (review), `range eval Match arm` (similar), `prediscover stdlib` (code), `build cache key` (code), `own tool unreleased` (code), `dense_map` (code), `spawn thunk layout` (code), `tls stream` (code), `marshal AxleString build` (code), `array idioms recognise` (code), `realloc idiom places` (code), `field_inline gate` (code); duplicates over `bounds/**`, `loops/** effects/** layout/**`, `idioms/** loops/** numeric/** redundancy/**`, `codegen_lowering/**`, `runtime/** stdlib/**`, `lint/** 6-tools/** tools/**`.

Git (read-only): `diff --numstat`, `diff -U0/-U1/-U2` on the slice paths, `blame -L`, `merge-base --is-ancestor`, `log -1`, `grep -n` for `TraitRows::of(` (counts at HEAD and at base), `958` in `.claude/roadmap`, `__firstEmpty|__grow|__rehashInto`, `ll_try_dispatch_next|match_any_id` (empty), `parameter_reassignment`, `I-SEMA-` (pass 1).

Pass 1 searches are in `report-4.md`.
