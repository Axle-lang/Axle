# Report 2 (rev11): memory passes, concurrency/dispatch passes, hir_checks, pipeline, schedules

Tip read: branch fix/perf-and-leaks, committed versions of the files below (the uncommitted
edits in own_arg_temps/, returned_choice.rs, arm_ends.rs, control.rs, binders.rs were not judged).
Known items from rev8/9/10 that are still present in this tree are listed at the end and not
reported again as findings.

### 1. A refusal of the owned-container gate is turned into `None` and never reaches the journal
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/owned_graph.rs:123 (`plan`), and its callers owned_stack.rs:68 and owned_arena.rs:47. The second place is `verdicts()` at owned_graph.rs:134, which keeps every `Refusal`.
- What is rotten: `plan` does `inputs.verdict(self, container).ok()?` inside a `filter_map`. `verdict` returns `Err(Refusal::NotAPlainOwner | StdlibHandle | TeardownIsNotFieldRelease | ...)` and that enum is the one value that says why a container was left out. The `verdicts()` sibling keeps it, but its only production-looking caller is a test helper (owned_stack.rs:638). No file in the owned_* family writes a journal line (`grep -n journal` on owned_stack.rs, owned_arena.rs, owned_graph.rs: nothing). The module doc even says the gate is "atomic" and that "a caller cannot drop the answer unread" (owned_graph.rs:184-186), which `plan` does.
- Why it will hurt: the journal says "why is this container still heap" for every pass except this one. Someone debugging a missed stack promotion of an owned child gets no line, and the next refusal variant added to `Refusal` is dropped silently in both tiers without a compile error.
- Do this instead: `plan` returns `(Vec<PlannedContainer>, Vec<(Container, Refusal)>)`, or the gate files each `Err` through the decision journal (`Subject` = the container, `Outcome::Declined(blocker)`), once, in `OwnedGraphScan`. Delete the `ok()?`.
- Kind: BUG (silent refusal; CONV-037 spirit, brief rule 3)
- Size: OWN COMMIT (journal wiring plus a sample or unit test)
- Checked: owned_graph.rs:120-130, 134-139, 184-237; owned_stack.rs:57-68, 629-640; owned_arena.rs:40-50; greps for journal/record in the three files. Certainty 85%.

### 2. One refusal of `suspending::derive`, three fallbacks, decided by three callers
- Where: crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/graph/parking_callees.rs:44-47 (`Err(_) => ids.collect()`: every function parks); crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_clone/mod.rs:47-49 (`let Ok(frames) = ... else { return; }`: cut nothing); crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check.rs:39 (`suspending::derive(...).ok()`: `frames` becomes `None`, `frame_form_journal::file` is skipped, nothing is journaled).
- What is rotten: the same `CfgError` from `from_hir::build` is answered three ways in three crates' passes. Each site writes its own comment about direction, and each direction is defensible alone. Together they mean "the suspension graph could not be built" has no single meaning. `from_hir.rs` says the error "cannot happen" and "is propagated rather than swallowed: a dropped edge is a call the fixpoints never learn about, and *that* is silent" (from_hir.rs:~120-130). The launch check then does exactly the silent drop that doc forbids, one layer up.
- Why it will hurt: the day the graph can fail for a real program, the check, the clone and the bounds scan disagree about the same program, and the only trace is three independent fallbacks.
- Do this instead: `derive` returns an answer type that names the unknown case (`SuspensionAnswer::Known(frames) | Unknown(CfgError)`) built once in axle_sema_facts, with one documented fallback method (`frames.or_every_function_parks()`, `frames.or_none()`), or derive is made total on its input and the three callers `expect` the invariant. The launch check should journal the `Unknown` case.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT
- Checked: the three sites above; from_hir.rs:89-143 doc; derive.rs:24-60. Certainty 80% that the three answers are inconsistent by design-ownership; 60% that any of them is wrong today (the error is documented as unreachable).

### 3. Each blocking check rebuilds the tables the check before it already built, because the schedule row cannot carry them
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs:58 (`let sources = ResultSources::of_program(program);`, commented "The schedule runs this row on `(program, errors)` alone, so it cannot share the table `ownership::check` builds"); ownership/mod.rs:31-33 (builds `OwnershipFacts` and `ResultSources`); hir_checks/concurrency/launch_check.rs:40 (builds `OwnershipFacts` again); hir_checks/ownership/final_exit/mod.rs:49-50 (observe builds `OwnershipFacts` and `ProgramCallees::solved_returns`); pipeline/checks_schedule.rs:55-71 (the `check(label, requires, run: fn(&HirProgram, &mut Vec<SemanticError>))` row helper).
- What is rotten: the row type fixes the signature to `(program, errors)`, so every check that needs the ownership table rebuilds it. The comment at closeable_check.rs:56-57 is the author admitting the table is built twice and calling it a design constraint. The ownership check at ownership/mod.rs:29-31 even says "Built once for the whole program ... a per-function build would re-derive them". So the authors know the cost and rebuilt it per row anyway.
- Why it will hurt: each `OwnershipFacts::build` walks every function; the blocking checks alone build it at least three times per compile. Adding a fourth check that needs `ResultSources` repeats the pattern. There is also no guarantee the rebuilt copies are equal if a check ever runs after a rewrite.
- Do this instead: one `CheckFacts { ownership: OwnershipFacts, sources: ResultSources }` (or a lazy version, like `factory_inline/shape.rs` `LazyFacts`, which already exists in this tree) built in `checks_schedule::blocking_checks` and handed to every row through the row signature `fn(&HirProgram, &CheckFacts, &mut Vec<SemanticError>)`. Delete the local builds in closeable_check.rs:58, launch_check.rs:40 and ownership/mod.rs:31-33.
- Kind: DUPLICATE
- Size: OWN COMMIT (signature change across the check rows; a FIXUP only if kept local)
- Checked: the grep list above (`OwnershipFacts::build` non-test sites in hir_checks), checks_schedule.rs:55-71 and 132-263, closeable_check.rs:40-67. Certainty 80%.

### 4. The escape family builds `OwnershipFacts` three times, and the module doc says it shares one
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/mod.rs:1-3 (module doc: "Two passes over the shared `OwnershipFacts`"), escape/mod.rs:111 (`stamp_escapes`), escape/mod.rs:142 (`promote_stack_allocations`), escaping_allocations.rs:36 (called from dispatch/ctor_inline/mod.rs:121). Same `ResultTables::of(program, &facts)` rebuilt in stamp_escapes (mod.rs:112-113) and escaping_allocations (escaping_allocations.rs:37-38). `ProgramCallees::solved_returns` (the returns_fresh fixpoint) is solved separately in hir_analyses/memory/object_sharing/mod.rs:52, hir_passes/memory/result_alias.rs:56, hir_passes/memory/synth_destructors/field_payloads.rs:27 and hir_checks/ownership/final_exit/mod.rs:50.
- What is rotten: the escape module says it runs over "the shared `OwnershipFacts`". It does not: each entry point rebuilds it, and `escaping_allocations` runs a whole escape analysis inside `ctor_inline` before `stamp_escapes` runs it again. `promote_stack_allocations` line 142 builds a fresh table although `stamp_escapes` built one 30 lines earlier. Contrast loop_arena_scope/run.rs:17-24, which gives the reason for its rebuild ("the rewrites between the escape pass and this one move call sites"): that is the model, and the escape family does not say why its rebuilds are needed.
- Why it will hurt: about twenty production `OwnershipFacts::build` sites exist across sema_passes, and the returns_fresh fixpoint is solved at least four times. Each new reader adds a rebuild. A reader that changes a stamp between two builds makes two answers to one question (see the rule "one owner per fact").
- Do this instead: fix the module doc now (it is a lie). Then either one facts value per schedule stage passed by reference, or a comment at each rebuild naming the rewrite that intervenes; where no rewrite intervenes between two reads, reuse. I did not verify whether any pass rewrites the program between `stamp_escapes` and `promote_stack_allocations`; the doc does not say.
- Kind: DOC (module doc) + DUPLICATE (work)
- Size: the doc line is a FIXUP; the rebuild removal is OWN COMMIT
- Checked: escape/mod.rs full file; escaping_allocations.rs:25-50; ctor_inline/mod.rs:96-134; grep of `OwnershipFacts::build` and `solved_returns(` (production only, tests excluded by name). Certainty 95% on the doc lie, 65% that every rebuild is avoidable.

### 5. Four different lists answer "may this expression's operands not run?", and they disagree
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/materialize_temps.rs:126-170 (`defers_evaluation`); crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/unconditional.rs:152-168 (`defers`); crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/joined_tasks/flow.rs:179-235 (the `Awaits::visit_expr` arm list); the visitor arms at escape/collector/walk.rs:232-269, escape/handover/appearances.rs:240-286 and escape/arena/frame_escape/visit.rs:223-239 repeat the same grouping inline.
- What is rotten: the answers differ, cell by cell:
  - `SafeField`: deferred in `unconditional::defers` (line 160), eager in `defers_evaluation` (materialize_temps.rs:177).
  - `AwaitTimeout`: deferred in `unconditional::defers` (line 166), eager in `defers_evaluation` (materialize_temps.rs:215).
  - `FnValue`, `EnvCapture`: deferred in `defers_evaluation` (lines 162-163), absent from `unconditional::defers`, so treated as eager there.
  - `Await`: eager in `defers_evaluation`, while the doc of `unconditional::defers` says "`Await` defers too".
  The `defers_evaluation` doc says the failure of omission is silent in both directions. The authors saw the question; they answered it four times.
- Why it will hurt: a producer hoisted by materialize_temps under an `AwaitTimeout` or `SafeField` operand is a call the program may skip (the doc's own words: "a deferred form wrongly descended runs a call the program skips"). Whether the current answers miscompile is not settled by reading; the point is that nothing forces the answers to agree. The next HIR variant is added to one list and not the others.
- Do this instead: one exhaustive `fn operands_may_skip(&self) -> bool` on `HirExprKind` in `crates/0-base/axle_hir/src/expr/predicates.rs`, which already holds the other expression predicates (`is_pure_arith_leaf`, `can_be_discarded`). Each reader asks it, and the per-reader exceptions (`Prefetch`, the loop's post-dominance rule) stay as named local arms. Replace the four copies.
- Kind: DUPLICATE / LAYER (shape predicate in sema that axle_hir owns)
- Size: OWN COMMIT (touches axle_hir and three sema passes; a behaviour check per reader before merging)
- Checked: the four match arm lists side by side; materialize_temps.rs:20-28 (module doc "a blocklist naming the forms"); unconditional.rs:136-150. Certainty 90% that the answers differ; 35% that one of the differences is a miscompile today.

### 6. The spawn handover is written by three writers, each one reading the one before
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/stamp.rs:110 (`Baseline::visit_expr` writes `set_handover` and `set_result`), stamp.rs:81 (`hand_over` writes `set_handover` and falls back to `spawn.arg_handover(index).clone()` at line ~74-79), and joined_tasks/mod.rs:352-364 (`Promote::lend_handles` reads the current handover and rewrites `Abandoned` to `Lent`). Ordering is set by the walk order in entry.rs:69-78.
- What is rotten: one fact (what each argument of a launch hands over) has three writers, and the second and third depend on the first having run and on the visit order. stamp.rs's header argues "the block question is answered first ... and applied after the statement's own walk so the baseline never overwrites it", i.e. the ordering is the correctness argument, and it is carried by comments. `Promote` changes only `Abandoned` entries, which is a fourth rule hidden in a visitor.
- Why it will hurt: the fact is consumed by drop_insertion, launch_check and codegen. Reordering the calls at entry.rs:69-78, or a new walk added before `joined_tasks::stamp_joined_launches`, silently changes which argument a task owns.
- Do this instead: compute each launch's `Vec<ArgHandover>` once, from one table that already gathers `Handed` (baseline + block question + joined-task answer), and have `joined_tasks` return the set of lent argument indices as a value (its `JoinedLaunches` already exists) that the single writer applies. Then `set_handover` has one call site.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT
- Checked: stamp.rs full header and 1-115; joined_tasks/mod.rs:330-370; entry.rs:40-80; mod.rs of handover (the module doc names the three steps). Certainty 75%.

### 7. The same two tables are built twice inside one function, and "has a destructor" has two derivations
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/owned_stack.rs:49-50 and escape/arena/mod.rs:64-65 (`ClassTeardowns::of_program` and `OverwrittenFields::of_program`, both called from `promote_stack_allocations` in escape/mod.rs, through `promote_owned_children_to_stack` and `promote_arena_allocations`). `destructor_classes()` is called in escape/mod.rs:112, escaping_allocations.rs:37, dispatch/ctor_inline/mod.rs:137, analyses/layout/field_inline/gate.rs:25, drop_insertion/program/program_facts.rs:106, enum_teardown_check.rs:132, field_release.rs:46.
- What is rotten: the two sub-passes called from one entry point each rebuild the same pair of tables, and the arena pass's copy is built after the stack pass has already rewritten the program, which is the only reason a rebuild could be right (nothing in the code says so). Separately, `ClassTeardowns` reads the stamped `class_facts().dtor`, while `destructor_classes()` (axle_hir/src/query/lookup/destructors.rs:95) re-derives the set from functions and class names (`DtorIndex::build`). Two answers to "which classes own a destructor" exist, and nothing asserts they agree.
- Why it will hurt: a class with a stamped destructor that `DtorIndex` misses (or the reverse) changes whether the arena may hold it (destructors.rs:88-90 says a destructor class must never be arena-promoted). The two derivations will diverge silently the first time a synthesised destructor is stamped under a different name.
- Do this instead: build `ClassTeardowns` and `OverwrittenFields` once in `promote_stack_allocations` and pass them to both sub-passes (a FIXUP, no behaviour change, provided the arena pass does not depend on the stack pass's rewrite of the tables; if it does, say so in the function). Pick one source for "has a destructor" (the stamp, since `synth_destructors` writes it) and delete the other or assert equality in a test.
- Kind: DUPLICATE (work) + DUPLICATE (two derivations)
- Size: the hoist is a FIXUP; the single-source decision is OWN COMMIT
- Checked: owned_stack.rs:40-75 and 625-640; escape/arena/mod.rs:58-80; destructors.rs:84-110; grep of `destructor_classes()` and `ClassTeardowns::of_program` (production sites above). Certainty 90% on the double build; 50% that the two derivations diverge in practice.

### 8. `walk_expr` is a 341-line match with policy inlined in two arms, and nobody can read it in one screen
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/walk/expr.rs:45-386 (`walk_expr`); the `Call` arm at lines ~56-74 (argument walk, `apply_call_consume`, `release_element_views`, then a loop that calls `state.forget_dropped_places(root)` with a three-line rationale); the `Assign` arm at ~76-91 (its own rebind rule); flow/walk/stmt.rs:48 `walk_stmt` (182 lines); final_exit/effects/values.rs:19 `value` (123 lines).
- What is rotten: a 340-line `match` that is a dispatcher in name and a policy file in fact. The "an object passed whole may be refilled by the callee, so what was released by hand inside it is no longer known to be gone" rule lives in the `Call` arm, while the equivalent state change lives in `state.rs:111` (`forget_dropped_places`). The reader must hold both to see the invariant. CLAUDE.md §6 asks for "a named function for each step" when a body holds a loop and a match.
- Why it will hurt: the next person adding an `HirExprKind` arm will edit a 340-line function, and the forget rule will drift from `state.rs` the first time one of the two is changed.
- Do this instead: `fn walk_call(t, c, ty, span, state)`, `fn walk_assign(...)`, `fn walk_share(...)` for each arm over ~10 lines, and `State::after_call_passes_object(&mut self, args: &[HirExpr])` in `flow/state.rs` beside `forget_dropped_places`, so the rule has one home. The dispatcher arm becomes one line per variant.
- Kind: UNREADABLE / LAYER (rule in the wrong file)
- Size: FIXUP (extraction, no behaviour change)
- Checked: expr.rs:45-120 read in full; state.rs:100-142 (the four `forget_*` methods); grep `forget_dropped_places` (one production caller). Certainty 95% on size and shape.

### 9. Shape predicates on HIR nodes are free functions in sema passes, where axle_hir/src/expr/predicates.rs holds the house's own version of the same kind of question
- Where: escape/owned_arena.rs:324-329 (`is_arena`, `is_heap`: one-line `matches!` on `HirExprKind`); escape/handover/entry.rs:155 (`is_escaped_heap_alloc`); hir_passes/memory/materialize_temps.rs:224 (`may_hand_over_a_string`: a shape over `HirExprKind` and `HirType`); hir_passes/memory/string_acquire/owned_arrays.rs:130 (`builds_a_buffer`); hir_passes/memory/unzeroed_alloc/local_uses.rs:24 and 32 (`block_can_divert`, `stmt_can_divert`); hir_checks/concurrency/closure_capture.rs:47 (`holds_an_environment`).
- What is rotten: CONV-041 and the memory file "HIR classifiers live in axle_hir" both say these are methods of the type they answer about. `expr/predicates.rs` already holds `is_pure_arith_leaf`, `can_be_discarded`, `is_counted_projection`, so the house pattern exists and these are the ones that did not follow it. `is_arena`/`is_heap` are two free functions that each ask one question about one `HirExprKind` variant; they belong beside the other `HirExprKind` predicates.
- Why it will hurt: a shape predicate written in a pass is one more place to be wrong about a variant, and a reader looking for "what is a heap allocation" will not find it in axle_hir.
- Do this instead: `HirExpr::is_heap_allocation()`, `is_arena_allocation()`, `may_hand_over_an_owned_string()`, `can_divert()` (on `HirBlock`/`HirStmt`) in `crates/0-base/axle_hir/src/expr/predicates.rs` or the module beside each type; the passes call the method. The `is_escaped_heap_alloc` read of `alloc.escape` stays in sema (it reads a stamp), and its name should say so.
- Kind: LAYER
- Size: OWN COMMIT (crosses into axle_hir; needs the docs of axle_hir updated in the same commit)
- Checked: grep of `fn [a-z_]+\(\s*[a-z_]+: &Hir(Expr|Stmt|Block|LValue|Function|Local)[^,]*\)\s*->\s*bool` in hir_passes/memory, concurrency, dispatch, hir_checks (about 30 hits, the ones above are the strongest); predicates.rs function list. Certainty 75%.

### 10. A `let _ =` that exists only to silence an unused-import lint in a test
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/slot_class/mod.rs:280-281 (inside `mod tests`, which starts at line 92): `// Suppress unused-import lint when TypeId isn't otherwise needed.` followed by `let _ = TypeId::new(0);`.
- What is rotten: a test line whose only job is to make an import used. The comment describes the lint, not the reason the import exists. The same test file creates `TypeId::new(0)` at lines 495 and 518 as real values, so the import is needed elsewhere in the file's other test helpers, and the line 281 is dead code kept "in case". CLAUDE.md §6: "No dead code 'in case'".
- Why it will hurt: nothing; it is a test. It is the kind of line that a later refactor copies into production.
- Do this instead: delete lines 280-281, and if `TypeId` is unused in that test function, remove the `use` from that function.
- Kind: UNREADABLE (shadow)
- Size: FIXUP
- Checked: slot_class/mod.rs:230-285 and 490-520 read; grep of `TypeId` in the file. Certainty 70% (I did not compile to confirm the import is local to that one test).

### 11. Two comments in the pipeline narrate a process order instead of stating an invariant
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check.rs:37-38 ("Rows are built, not read: `trait_dispatch_rows` is assigned after this check."); the `drop_unjudged_bodies` doc in pipeline/program_run.rs (about lines 186-196) reads "After the pre-check table, whose rows are the last to mint a call ...".
- What is rotten: "is assigned after this check" describes the schedule, not the code, so it goes stale the day the rows are reordered, which is exactly what CONV-031 bans. The `program_run.rs` doc is correct today, but it is the same kind of sentence: it orders steps by their position in a table.
- Why it will hurt: when the table moves, these two comments lie with full confidence.
- Do this instead: state the reader's invariant. For launch_check: "The rows the frame forms read are not yet built, so the launch rule does not use them; `trait_dispatch_rows` is therefore only built where a check needs it." For `drop_unjudged_bodies`, keep the mechanism ("a row that mints a call to an uncalled body must run first") and drop the ordinal phrasing.
- Kind: WORDING
- Size: FIXUP
- Checked: launch_check.rs:30-50; program_run.rs:186-232. Certainty 60%.

---

## Known from rev8/9/10 and still present in this tree (not new findings)

- Escape imports drop_insertion internals: escape/result_tables.rs:23-26 (`drop_insertion::program::callee_returns`), escape/collector/mod.rs:28 (`CallMoves`, `TakenFields`), escape/mod.rs (`TakenFields`), handover/entry.rs (`CallMoves`). rev10 2b#12, still open.
- String-array release is run as a statement outside every table: pipeline/program_run.rs:265-267 (`upgrade_string_array_releases`), allowlisted at tools/watchdogs/check_pass_is_scheduled.sh:31. rev10 2b#18, still open.
- The three E06xx value/trait checks run outside the tables too (program_run.rs `run_value_trait_check`), allowlisted in the same watchdog file. Documented debt.
- `SpawnResult::Discarded` has two writers: handover/stamp.rs:112 (Baseline) and the `set_result` on the same spawn (rev10 2b#19).
- `escape/mod.rs` `stamp_escapes` and joined_tasks `Promote` both write `AllocEscape`: the second only for promoted allocations (joined_tasks/mod.rs:364); this is the same shape as finding 6, not separately counted.
- No file in the non-drop_insertion part of sema_passes exceeds 450 production lines (checked by awk on each file before the first `#[cfg(test)]`); no finding there.

## Positive notes, briefly (so the reviewer does not chase them)

- `caller_reach/reach.rs` `closed_over` uses the kernel `propagate`, not a rebuilt engine.
- `loop_arena_scope/run.rs:17-24` gives the reason for its own `OwnershipFacts` build. That is the form the other rebuilds should take.
- `hir_checks/ownership/mod.rs:29-31` says why the table is built once. Finding 3 is that the same file's siblings do not follow it.
- `parking_callees.rs` header states its direction of error ("toward parking") explicitly.

## Searches run

findery, about 18 calls, short of the 30 the brief asks for; I stopped when the hits repeated the same few files:
- usage: "escape pass imports drop_insertion internals call results"; "string_array_release schedule table pass registration"; "suspension graph cannot be built fallback every function parks".
- similar: "OwnershipFacts built again per pass"; "shape predicate on HIR expression free function in sema passes"; "does this expression defer its operands conditional evaluation blocklist".
- divergence: "two passes stamp the same field"; "caller reach reach relation computed per pass"; "destructor classes derived on demand rather than stamped".
- code / review / error / flow: "call graph built again in a pass walk over every function"; "refusal dropped silently ignored result of a check"; "schedule row signature cannot share the table built by the check"; "owned container verdict refusal NotAPlainOwner journal"; "spawn handover written by baseline then overwritten by joined launches".
- duplicates with paths: escape/**, hir_checks/**, concurrency/** + dispatch/**, caller_reach + synth_destructors + string_array_release + unzeroed_alloc.
- Not run: sync (the brief says the index is synchronised), and the docs / doc-sync intents for the area pages beyond the hits above.

git grep (production sites, tests excluded by name): `OwnershipFacts::build`, `from_hir::build`, `CallerReach::of`, `TraitDispatch::of`, `ResultSources::of_program`, `ProgramCallees::solved_returns`, `destructor_classes()`, `ClassTeardowns::of_program`, `OverwrittenFields::of_program`, every `.set_<fact>(` call in memory/concurrency/dispatch/hir_checks, `.ok()` / `.ok()?` / `let _ =` / `Err(_)` in those trees, and shape free functions `-> bool` over Hir nodes.

Not read in full: most of the 22,000 lines of part-2.diff. I read the files behind findings 1 to 11 and the file headers / first 100 lines of the rest. Specifically NOT read, or read only through grep or findery: caller_reach/{name_lives,field_writers,view_life}.rs, own_arg_temps/* (also uncommitted), caller_reach/reach.rs (only the closed_over path), synth_destructors/{shared_slots,field_cleanup,teardown_set,runtime_class,plan,enum_teardown,owned_string_fields,field_payloads,explicit_tail}.rs, owning_tuples.rs, string_array_release/{disqualify,mod}.rs, unzeroed_alloc/*, string_acquire/*, refcount_balance/*, retention.rs, result_alias.rs, returned_choice.rs, the dispatch/* files (except param_passing stamp/read_only, ctor_inline mod), concurrency/machine_lowering/* and machine_clone/*, hir_checks/ownership/{mut_value,mut_struct,borrow_escape,closeable_check/*,final_exit/{solve,effects/*},flow/{gifts,one_site,transfers,field_chain,state,tracker,dependents/*}}, hir_checks/{types,exceptions,traits,ctor_field_init,flow/*}, pipeline/checks_schedule.rs (only the row helper and blocking_checks head), pipeline/whole_order.rs, the hir_passes/transforms_schedule tables (only pre_check's first rows), hir_analyses/schedule.rs (only its test).
