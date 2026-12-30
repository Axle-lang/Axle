# Report 4 (hostile review, slice 4, read only)

Scope read: production Rust in codegen (`axle_codegen_lowering` drop/refcount/enum/builtins/class-layout files), runtime `result_drop.rs` and `coro/types.rs`, sema `hir_analyses/loops/loop_bounds_hoist` (run, scan, stable_callees), `hir_analyses/bounds/range/eval.rs`, `hir_analyses/effects`, the `TraitRows` call sites across sema, the lint `confine/table.rs`. Coverage is thin against the 843-entry index: see the end.

### 1. `emit_shared_dec` hard-codes `MaybeNull` in codegen, so a nullability decision is taken in the lowerer and not read from a stamp
- Where: `crates/3-codegen/axle_codegen_lowering/src/stmt/drop_enum.rs:213-225` (`emit_shared_dec`), called from `emit_payload_release` (188-211)
- What is rotten: `emit_refcount_dec_with_drop(cg, sv, class, atomicity, PointerNullability::MaybeNull)` is a literal in the lowerer. The release shape `ReleaseShape::Shared(class)` carries no nullability, so codegen decides "this slot may be null" for every enum payload by itself. The doc says the guard is there "whatever the type says", which is exactly the decision CONV-001 forbids codegen to take.
- Why it will hurt: the day sema proves an enum payload non-null (a `match` that moved out, a freshly built `Some`), the dec still carries the guard and nobody knows whether the proof was meant to be used here or not. Two places now own the nullability of the same slot kind.
- Do this instead: add `nullability: PointerNullability` to the `ReleaseShape::Shared` payload, stamped by the sema pass that writes `VariantTeardown`; `emit_payload_release` reads it. Keep the MaybeNull answer as the stamped default for the zeroed-memset case, and say in the sema doc why.
- Kind: LAYER. Size: OWN COMMIT (touches a verdict shape in axle_hir_core and its serialisation).
- Checked: `drop_enum.rs:213-225` and `null_guard.rs` (the guard itself is a pure reader of its argument, fine); `git grep ReleaseShape::Shared` for the writer. Certainty 70%. Conservative direction (keeps the guard), so this is a layering fault, not a miscompile.

### 2. `eval` in range analysis is one 365-line `match` with the Match, Assign, Compound and IncDec arms written inline
- Where: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/eval.rs:63-428`; the `Match` arm at 231-257 has a loop, an `env.clone()` per arm, a guard evaluation and a `join_env` fold in one body
- What is rotten: 64 arms, several of them 20 to 45 lines of logic (`ArithBinary` 99-124, `Compound` 171-194, `IncDec` 195-219, `Match` 231-257). A closure-free nested loop with a merge in the middle of a dispatcher is the exact shape the house rules call unreadable. A reader cannot see the dispatch table any more because the bodies have no names.
- Why it will hurt: the next person adding a variant reads 365 lines to learn where `Match` joins its arms; a fix to one arm's env handling looks like a fix to the whole function.
- Do this instead: keep `eval` as the exhaustive dispatcher (CONV-003 holds) and move each non-trivial arm into a named function: `eval_match(ctx, env, m, mode)`, `eval_compound_assign`, `eval_inc_dec`, `eval_arith`. The `Match` helper is the one that deserves the doc about the zero-arm `⊥` guard.
- Kind: UNREADABLE. Size: FIXUP (extraction, no behaviour change; can be a fixup into the commit that last touched eval.rs, `76403c1a4e` is the last commit on the file).
- Checked: the full arm list with `awk` over lines 63-428; read 231-257 and 75-87. Certainty 90% on the fact, 60% that the reviewer would not call it fine.

### 3. Three exhaustive matches on `HirType` in codegen pick the key category of `hash_key`, `compare` and `sortKey`
- Where: `crates/3-codegen/axle_codegen_lowering/src/builtins/hash.rs:68-125` (`lower_hash_key`), `builtins/cmp3.rs:66-128` (`compare`), `builtins/sortkey.rs:85-131` (`lower_sort_key`)
- What is rotten: all three decide "integer, narrow integer, user enum tag, nullable object, class or trait address, string, other" from `args[0].ty.peel_ownership()` with the same predicates (`read::layout::is_user_enum`, `nullable::is_nullable_object`) and the same long list of refused variants. The three lists have already drifted in shape: `cmp3` gives `User(id)` a backing signedness, `hash` gives it a tag mix, `sortKey` refuses both. A new `HirType` variant must be named in three places.
- Why it will hurt: a fourth builtin over keys (a `distinct`, a radix sort on a new scalar) copies one of them; when someone widens which enum tags are integers, two of the three keep the old answer and two hash maps disagree on a key.
- Do this instead: one sema-side verdict (`KeyKind` or a `Comparable` table in `axle_hir_core::verdict`, stamped on the builtin call by `hir_analyses`), read by the three lowerers in one `match`. Until then, one codegen function `key_kind(cg, ty) -> KeyKind` used by the three, so the variant list exists once.
- Kind: LAYER and DUPLICATE. Size: OWN COMMIT.
- Note: already in the ledger as refactor §552 (findery `refactor.md:1621`). Reported here because the three copies are what the ledger entry describes, and the entry does not say where the stamp goes. Checked: the three files, findery usage and similar-code legs. Certainty 85%.

### 4. `TraitRows::of(program)` is recomputed by 18 production call sites in one pipeline
- Where: `crates/2-sema/axle_sema_facts/src/call/resolution/trait_rows.rs:93` (the builder); callers include `effects/callee_writes.rs:44`, `effects/may_throw.rs:73`, `effects/termination/compute.rs:24`, `hir_passes/reach/reached.rs:71`, `reach/type_edges.rs:106`, `drop_insertion/program/callee_returns.rs:62`, `concurrency/machine_clone/mod.rs:45`, `hir_checks/concurrency/launch_check.rs:38`, `machine_lowering/launch/backing.rs:103`, `loop_bounds_hoist/run.rs:45`, `bounds/relational/graph/parking_callees.rs:42`, `axle_sema_facts/.../ownership/retention.rs:159`, `.../place/result_sources.rs:123`, `axle_lsp/hover/waiting.rs:42`
- What is rotten: each caller walks every function, every class and every box row to build the same `by_trait` table. No one holds it. The pass scheduler runs all of them against an unchanged program in the same stretch of the pipeline, so the same answer is built a dozen times and the sites can disagree on it the day one of them is given a different row list (the `scan.rs:442` test already does that).
- Why it will hurt: compile time on big programs (ledger perf §186 says the same), and the day a new row source is added to `TraitRows::of` only the callers that are rebuilt see it; a cached copy keeps the old answer.
- Do this instead: `TraitRows` stamped once by the schedule (a `FactSet` entry in `hir_analyses/schedule.rs`) and passed to passes through the analyses context, not re-derived inside each pass. Pass-local `of` goes away.
- Kind: DUPLICATE. Size: OWN COMMIT.
- Checked: `git grep -c "TraitRows::of("` gives 18 in the tree, 18 at base `068a26272b`, so this predates the branch. Findery `usage` and `similar` legs. Certainty 95% on the count, 80% that the build cost is real (not measured).

### 5. `ResultDrop::from_abi` answers an unknown discriminant with "release nothing" through a wildcard arm
- Where: `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs:68-77`, `_unrecognised => Self::None` at line 75
- What is rotten: a codegen/runtime mismatch on the kind word becomes a silent leak with no diagnostic and no `debug_assert`. The doc justifies it as "leak-safe", and the test `test_drop_kind_outside_the_abi_decodes_to_no_release` pins it. But the runtime has two decoders (`ResultDrop::from_abi` here and `SlotDrop::from_abi` in `coro/types.rs:50`) that answer the same question with the join-state arm handled differently, which is the known finding 3b#10 of rev10.
- Why it will hurt: a new `SLOT_DROP_*` added in `axle_common::abi` but not in one decoder leaks every result of that kind forever, and the only signal is the RSS graph.
- Do this instead: a single decoder in `axle_common::abi` (the enum the discriminants come from), and an exhaustive match on the runtime side with no `_` arm; `debug_assert!` on the unknown path in debug builds, leak in release.
- Kind: BUG-risk / LAYER. Size: OWN COMMIT. Note: the wildcard is documented, so this is a design objection, not a defect. Certainty 60%.

### 6. The `I-SEMA-5` invariant id in three production comments points to a process document, and the document gives it another meaning
- Where: `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/run.rs:49`, `.../loop_bounds_hoist/groups.rs:109`, `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/mod.rs:272`; the reference is `.claude/audit/proposals/build-and-testing/FUZZING_18_05_2026.md:315` (table row: I-SEMA-5 = "every referenced TypeId resolves")
- What is rotten: CONV-031 bans `.claude/…` pointers and audit tags in code. The id itself is not defined in any code or design page; its meaning depends on which document one reads (the audit table says TypeId resolution, lines 289-290 say node-id uniqueness and that `invariants.rs` cites it as such). A reader who follows the id lands in a dated audit that is allowed to be deleted.
- Why it will hurt: the comment in `run.rs` says the restamp keeps node ids unique, which is true, but a future audit renumbers the table and nothing goes red.
- Do this instead: say the invariant in words in the comment ("node ids stay unique program-wide"), and put the id in `docs/internal/sema/` next to the invariant it names, if it is kept at all. `run.rs` also carries a 15-line doc on `run` that is a page, not a doc comment (CONV-029); move the template-skip rationale to `docs/internal/sema/analyses/loops` and keep two lines.
- Kind: DOC. Size: FIXUP (comment text only).
- Checked: `git grep "I-SEMA-"` (13 files, 9 in audit or tests); the audit file lines 289-316. Certainty 95%.

### 7. `inlined_child` re-derives which class is inline from the declared field type, next to the sema stamp that already says which field
- Where: `crates/3-codegen/axle_codegen_lowering/src/read/class/layout.rs:48-74`; the stamp is `HirProgram::inline_fields: HashMap<TypeId, HashSet<FieldIndex>>` (`axle_hir/src/program/hir_program.rs:321`), written by `layout/field_inline/run.rs` after `gate.rs:44` checks `directly_owned_user()`
- What is rotten: the stamp is a set of logical field indices, so the child's TypeId is recovered in codegen by peeling the declared type again, and the doc says so ("a chosen field whose type is not `HeapOwned<User>` answers `None`"). The fact "field 2 of Host is an inline Child" therefore lives in two places that must agree. The `None` branch is unreachable under sema's gate, and if it were reached it would return "pointer" for a field laid out inline. The doc calls that the failure the function exists to prevent.
- Why it will hurt: a later change that lets sema inline a `T | null` or a trait child writes the set, and codegen silently addresses those fields as pointers (the exact bug its own doc names) because the shape check is still `HeapOwned<User>`.
- Do this instead: `inline_fields: HashMap<TypeId, HashMap<FieldIndex, TypeId>>` (field to child class), written by sema, read as is; delete the shape check or turn its `None` into the internal error `release_of_inlined_field`-style. Note the test `test_inlined_child_refuses_a_chosen_field_that_is_not_an_owned_class` pins the defensive path, so that test changes with it.
- Kind: LAYER. Size: OWN COMMIT (serialised field, schema bump per the house tripwire).
- Checked: `read/class/layout.rs`, `layout_tests.rs:287-302`, `gate.rs:44`, `object-layout.md` "What codegen does with it". Certainty 75%.

### 8. Two Rust functions named `register_exit_release`, one a forwarder over the other, and the name hides the difference
- Where: `crates/3-codegen/axle_codegen_lowering/src/ctx/scope_stacks.rs:253` (the state: pushes an `ExitRelease`, returns `Option<ExitReleaseId>`) and `exceptions/exit_release.rs:90` (the emitter wrapper: turns the id into an `Int` selector or the "owes nothing" selector)
- What is rotten: same name, two layers, the second only converts the answer. A reader grepping `register_exit_release` finds the wrong one half the time.
- Why it will hurt: a fix that changes the "nothing owed" value (`owes_nothing_selector`) has to be found by reading both bodies.
- Do this instead: the state one becomes `record_withheld_releases` (it records what is withheld), the emitter one keeps `register_exit_release` and says in its doc it returns the selector to store beside the exception.
- Kind: WORDING. Size: FIXUP.
- Checked: both bodies, `git grep -n register_exit_release`. Certainty 95%.

### 9. `is_stdlib_handle` exists as three pass-through layers over one set lookup
- Where: `crates/3-codegen/axle_codegen_lowering/src/ctx/program_codegen.rs:96-100` (method, forwards), `read/class/naming.rs:10-14` (free fn, `cg.hir.stdlib_handle_classes.contains`), with 3 callers `alloc/heap.rs:56`, `concurrency/launch/spawn.rs:215`, `:334` calling the method
- What is rotten: a method that only renames a free function that only tests membership. The brief's own rule: a door must refuse something; this one answers the same thing with a longer name. `spawn.rs` and `heap.rs` see a `ProgramCodegen` method, `naming.rs` sees a free function, the stamp is a third spelling of the same fact.
- Do this instead: delete the method on `ProgramCodegen`; callers use `read::class::is_stdlib_handle(cg, ty)`. (Or better, `cg.hir.is_stdlib_handle(ty)` on the HIR, where the stamp lives.)
- Kind: DUPLICATE / WORDING. Size: FIXUP.
- Checked: the three definitions, the three callers. Certainty 90%.

### 10. `is_class` is a single-caller free function that decides RTTI stamping by class-ness in codegen
- Where: `crates/3-codegen/axle_codegen_lowering/src/alloc/heap.rs:214` (the only call) and `:349-351` (`cg.class_def(ty).is_some()`)
- What is rotten: a helper with one caller wrapping an `Option` check; the decision "this object needs a `__type_id` tag" is a shape decision (is it a class?) made in the allocator lowerer, while sema knows which allocations are classes. Its own doc says "structs, enums, traits and aliases do not", i.e. a classification of the type.
- Do this instead: inline the check at the call site, or let sema stamp `carries_runtime_tag: bool` on the allocation. Inline is the FIXUP; the stamp is OWN COMMIT.
- Kind: LAYER / UNREADABLE (minor). Size: FIXUP for the inline; the stamp is a separate choice.
- Certainty 80%.

### 11. Codegen re-checks two sema decisions by HIR shape at the release site, a second derivation of each
- Where: `crates/3-codegen/axle_codegen_lowering/src/read/place.rs:63-93` (`refuse_inlined_release` reads `HirExprKind::Field` then `class::inlined_child`; `refuse_borrowed_release` reads `HirExprKind::Param` then `rc_convention == Borrows`)
- What is rotten: both are defensive assertions, and their docs say so ("a fault upstream"), but the first repeats the `inlined_child` derivation of finding 7 and the second repeats sema's `ParamRcConvention`. They are the only codegen functions in this slice that look at `HirExprKind` outside the dispatchers, and they do it to second-guess sema rather than to read a stamp.
- Do this instead: keep them as `debug_assert`-style checks in one place (`stmt/cleanup` or the release lowerer's entry), named as invariant checks, and delete one of the two derivations when finding 7 lands.
- Kind: LAYER (minor). Size: FIXUP.
- Certainty 60%: this is a deliberate belt-and-braces choice, so I rate it low.

### 12. `hash.rs`, `cmp3.rs`, `sortkey.rs` tests build the same helpers five times (`int_lit`, `module_ir`, `emit_message`)
- Where: findery duplicates group 3 (`ops/tests.rs:36`, `stmt/tests.rs:28`, `functions/tests.rs:185`, `exceptions/tests.rs:31`, `exit/tests.rs:27`), group 10 (six `module_ir` copies, `alloc/free_tests.rs:41`, `alloc/shape_tests.rs:34`, `closures/tests.rs:28`, `alloc/trait_drop_tests.rs:41`, `exit/tests.rs:36`, `test_support.rs:37`), group 7 (`emit_message` in `binary/object/compose_tests.rs`, `machine_tests.rs`, `axle_link/src/linker_tests.rs`)
- What is rotten: a `test_support.rs` exists and five modules still copy its helpers. `module_ir` appears six times with the same 7 lines.
- Do this instead: one `test_support::int_lit`, `test_support::module_ir`; delete the copies.
- Kind: DUPLICATE. Size: FIXUP (test-only, no behaviour change).
- Checked: the findery duplicates output; not opened all six copies. Certainty 85% on the duplication, 50% that each copy is identical.

### 13. Two `SlotDrop`/`ResultDrop` decoders in the runtime, and the join-state arm is handled differently in each
- Where: `crates/4-runtime/axle_runtime/src/concurrency/coro/types.rs:50-55` and `result_drop.rs:68-77`
- What is rotten: known finding rev10 3b#10 ("two decoders of SLOT_DROP"). Re-reported only as the context of finding 5; it is not new.
- Kind: DUPLICATE. Size: OWN COMMIT (goes with finding 5).

### Items I looked at and rejected
- `ReleaseWords::of` (`concurrency/frame/result_release.rs`): reads the stamp, fine.
- `OwningVariant::of` / `owning_variants` (`stmt/drop_enum.rs`): errors propagate, no silent skip. Fine.
- `RefcountAtomicity::of_class` (`axle_hir_core`): conservative direction correct (unknown class is atomic).
- `ParkingCallees::of` (`bounds/relational/graph/parking_callees.rs`): on a failed fixpoint returns every function, the safe direction.
- `StableCallees::of` (`loops/loop_bounds_hoist/stable_callees.rs`): reads stamps; no quadratic walk.
- `cfg.rs` `elide_nodes` is a `HashSet`, so the `contains` in `loops.rs:213` is not quadratic.

### Searches run
- findery (8 queries, not 30): `TraitRows::of` usage; hash/compare/sort-key similar; `inlined_child` divergence (docs, code, duplicates legs); `emit_shared_dec` review (callers, tests, docs, similar legs); `I-SEMA-5` docs; `ResultDrop::from_abi` similar; `is_stdlib_handle` similar; `duplicates` on `crates/3-codegen/**`.
- git grep: `TraitRows::of(` counted in HEAD and in base `068a26272b`; `SLOT_DROP|DropKind` across runtime, codegen, common; `HirType::` and `HirExprKind::` matches in `axle_codegen_lowering`; `inline_fields`, `field_slots`, `requires_zero_init`, `is_stdlib_handle(`, `is_class(`, `refcount_atomicity`, `fn of_class`, `I-SEMA-`, process-marker words (`ledger`, `§`, `audit`, `Lot`, `for now`, `no longer`) across the slice.
- awk over the slice's production `.rs` files for functions over 110 lines.

### Files of the slice NOT read
- Nearly all of `part-4.diff` (5 MB, 843 index entries) was not read. Only the files named in the findings above, plus grep and awk coverage.
- Not opened: all of `crates/5-stdlib` (build.rs, build_modules, native/*), `crates/6-tools` (axle_cli build_cache, axle_fmt, axle_lsp, axle_mcp introspect), `crates/7-dev` (lint passes beyond `confine/table.rs`, axle_mcp), `tools/`.
- Not opened: `hir_analyses/effects/termination/*`, `tail_call*`, `may_throw.rs` beyond the call site, `bounds/relational/**` (apart from the names in the grep), `layout/field_inline/gate.rs` beyond line 44, `loops/loop_unroll`, `hir_passes/loops/licm`, `idioms/upsert_idiom`, `idioms/array_idioms`, `numeric`, `redundancy`.
- Not opened: runtime `ffi/marshal`, `concurrency/coro/primitive_wait.rs`, `blocker/call.rs`, `thread_result_release` and the rest of the runtime.
- Docs: only the excerpts findery showed (`object-layout.md`, `field-layout.md`, `type-mapping.md`, `stdlib-class-synthesis.md`, `refactor.md §552`, `perf.md §186`). No doc page was read in full, and no claim in `docs/internal` for this slice was verified against code beyond the snippets.
- Tests: not reviewed for "passes on broken code", apart from the findery snippets and `read/class/layout_tests.rs:287-302`.
- Uncommitted work in `own_arg_temps/`, `returned_choice.rs`, `arm_ends.rs`, `control.rs`, `binders.rs`: not in my slice and not read.
