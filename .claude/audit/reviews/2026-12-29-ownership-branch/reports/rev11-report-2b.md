# Report 2b (rev11): the part of part-2.diff that report 2 did not open

Scope: crates/2-sema/axle_sema_passes/src, branch fix/perf-and-leaks against base 068a26272b. Read only. No cargo, no build, no run, no git write. Only this file was written.

Attitude note: each accusation rests on lines opened in this pass. Where a claim is a guess about runtime behaviour, it says so and gives a certainty.

## New findings (branch-authored only)

### 1. `synth_destructors` gives a class with no function the crate ROOT, silently, and the reachability judge reads that crate
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/mod.rs:77-85 (`class_crate_map`, built only from functions), mod.rs:100 (`crate_of = |class| … unwrap_or(CrateId::ROOT)`), plan.rs:176-178 (comment "ROOT is the single-crate fallback"), runtime_class.rs:85 (`crate_of(base)`), hir_passes/reach/reached.rs:52 (`f.crate_id == built`).
- What is rotten: a class that declares only fields has no function, so it has no entry in the map. Its synthesised destructor and its runtime teardown are stamped ROOT. The fallback is spelled as a default, so nothing says a class with no function is a case at all.
- Why it will hurt: in a build whose crate is not ROOT, a dependency's field-only class has its destructor judged or dropped by a rule that reads the wrong crate. The damage is probably a check run on a dependency body rather than a dropped destructor, but I did not confirm that.
- Do this instead: take the crate from the type definition (one source), or refuse the plan with a typed error and a journal line when the class has no crate. Delete the ROOT fallback.
- Kind: BUG (latent) / LAYER
- Size: OWN COMMIT
- Checked: synth_destructors/mod.rs:69-100 and 176-198, plan.rs:130-180, runtime_class.rs:58-90, reach.rs:40-60 read. Certainty 50%. Not confirmed that a non-ROOT built crate can meet a field-only class.

### 2. `final_exit::observe` conflates two refusals, so a body with a finding that has no place is journalled as "not read back"
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/mod.rs:40-45 (`misdeeds` returns `Option`), mod.rs:27-31 (`None` goes to `note_unread`), mod.rs:42-45 (`places.of(finding)?`).
- What is rotten: `misdeeds` returns `None` for two different reasons: the walk stopped on a construct it does not follow, or a finding names a place the walk did not record. The caller records `BodyNotFollowed` for both. The second case means the body was read and a finding was dropped, but the journal says the releases were not read back.
- Why it will hurt: the journal is the only evidence a reader has about a body. A dropped finding is reported as an unread body, and nobody can tell the two apart.
- Do this instead: `enum Unfollowed { Construct, PlaceMissing }` as the error of `misdeeds`; `note_unread` receives it. A place-missing case records its own blocker or becomes a typed internal error.
- Kind: BUG (the journal lies) / UNREADABLE
- Size: FIXUP if the blocker is added to the existing enum; else OWN COMMIT
- Checked: final_exit/mod.rs read in full (111 lines); solve.rs:85-124 read. Certainty 70%.

### 3. The four lists for "operands may not run" disagree, and no table was kept in one place
- Where: materialize_temps.rs:126-170 (`defers_evaluation`), hir_analyses/loops/loop_bounds_hoist/unconditional.rs:152-168 (`defers`), hir_passes/memory/escape/handover/joined_tasks/flow.rs:179-235 (`Awaits::visit_expr`), own_arg_temps/operands.rs:129-237 (`lift_operand`, committed version), final_exit/effects/values.rs:19-142 (`value`).
- What is rotten: five walks decide what an operand that may not run does, and they name the kinds in five different ways. The table below settles it. About ten cells differ.
- Why it will hurt: a fix made in one list is not made in the others, and the next author adds a kind to one list and not the rest.
- Do this instead: one `fn may_defer(&self) -> Deferral` on `HirExprKind` in axle_hir (the shape question belongs there, CONV-041), returning `Eager | Conditional | Unknown` from an exhaustive match. The five walks ask that method.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT
- Checked: the five files read at the cited lines. Certainty 85% that the lists differ as stated; 40% that any cell gives a wrong program (see the table).

#### The side-by-side table (finding 3)

Columns: MT = materialize_temps::defers_evaluation; UC = loop_bounds_hoist unconditional::defers; JT = joined_tasks Awaits::visit_expr; OAT = own_arg_temps lift_operand (committed); FE = final_exit values::value. "eager" = treated as evaluated now; "defers" = treated as possibly not run; "lhs only" = only the left side walked.

| Expression kind | MT | UC | JT | OAT | FE |
|---|---|---|---|---|---|
| LogicBinary (`&&`, `or`) | defers | defers | lhs only; rhs joins not seen | lhs lifted, rhs named in place | rhs in `one_of` with empty arm |
| NullCoalesce | defers | defers | no joins counted in either side | rhs named in place, lhs lifted | both arms in `one_of` |
| Ternary | defers | defers | no joins counted in the arms | cond lifted, both arms named in place | arms apart, `one_of` |
| Match | defers | defers | no joins counted in the arms | scrutinee lifted, arms named in place | arms apart, `one_of` |
| MatchType | defers | defers | no joins counted | in `name_inside_operands` (leaf) | `InPart`, gives up |
| Block | defers | defers | no joins counted in the block | `rewrite_block` then `open_block` | `block_value` walked |
| Closure | defers | defers | not in the list (walks children) | leaf, no naming | leaf, walked |
| Spawn | defers | defers | no joins (launch args are the task's) | leaf | walked |
| CoroCreate / JoinCreate | defers | defers | not checked | leaf | walked |
| SafeField (`a?.f`) | eager | defers | not checked | `Field` arm, `lift_read` (eager operands) | receiver walked |
| AwaitTimeout | eager | defers | not checked | leaf, no naming | children walked |
| Await | eager | absent (eager) | not checked | special arm (launch args bound first) | children walked |
| FnValue / EnvCapture | defers | absent (eager) | not checked | leaf | walked |

Differences and what each can do (none run, none built):

- **SafeField: MT eager, UC defers.** UC refuses to hoist `a?.f` out of a loop; MT would lift it to a temp ahead of a sibling with side effects. Possible wrong program: `f(clear(&p), p?.n)` where `clear` nulls `p` and MT lifts the read first, so `f` gets the old value. Certainty 35%. Not built.
- **Await: MT eager, UC absent.** An `await h` moved ahead of a sibling that changes what `h` waits on. Possible wrong program: `f(bump(), await h)` where `bump` changes `h`. Certainty 30%. Not built.
- **AwaitTimeout: MT eager, UC defers, OAT leaf.** The three disagree on whether the wait may be moved. OAT never names its operands, so a `deadline` read inside a moved timeout is evaluated at a different time. Certainty 30%.
- **FnValue / EnvCapture: MT defers, UC absent (eager).** UC may hoist an `EnvCapture` read out of a loop body where a closure writes the captured slot, so the loop reads a stale value. Needs a mutable capture. Certainty 25%.
- **Joins in the arms (JT).** JT does not see an `await` inside an arm of `?:`, `match`, `??`, a block, or the rhs of `&&`. If join-all relies on JT, a join in an arm is not seen. Possible wrong program: `let v = c ? await h : 0;` with the handle never joined on the other path. Certainty 35%. The consequence depends on what the join finding decides, which I did not open.

Verdict on finding 3: no proven wrong program from the reading. The lists disagree in ten or more cells. The likeliest real harm is the JT blind spot for joins in arms, and it needs a probe.

### 4. `owning_tuples` and `returned_choice` say "ahead of" in their comments, and their `requires` are empty
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/pre_check.rs (rows `owning_tuples` and `returned_choice`, both `requires: &[]`). The comment above `returned_choice` says "Ahead of every row that reads a function's return paths, `synth_destructors` being the first"; the comment above `owning_tuples` says "Ahead of every other row".
- What is rotten: the order is held only by the position in the vector. `requires` is the mechanism the kernel checks (`check_order`), and it is empty for both rows. A reorder of the vector is not refused, and the comment is the only record.
- Why it will hurt: the next author moves `synth_destructors` above `returned_choice` for a reason, the kernel accepts it, and the exits of a returned choice are read before they exist.
- Do this instead: `requires: &["owning_tuples"]` on every row that reads tuples, and `requires: &["returned_choice"]` on `synth_destructors` and `escape_analyse`, so `check_order` holds the promise.
- Kind: LAYER / DOC
- Size: FIXUP
- Checked: pre_check.rs read (code-only, 402 lines); the diff added the two rows (+33/-7). Certainty 75%.

### 5. The comment at the `flow` row claims it runs "ahead of every transform below", which holds only inside the blocking table
- Where: crates/2-sema/axle_sema_passes/src/pipeline/checks_schedule.rs (comment above `check("flow", …)`, around lines 157-160); pipeline/program_run.rs:113-115 (pre-check runs before blocking checks).
- What is rotten: the pre-check table runs before `flow` and holds rewrites (`materialize_temps`, `string_acquire`, `synth_destructors`, which writes `DropOwnedObject` into destructor bodies). `flow` judges those rewrites, and the comment does not say so.
- Why it will hurt: a reader trusts "ahead of every transform" and does not check the pre-check half, so a new pre-check rewrite that writes a count at a store is judged by nobody.
- Do this instead: "ahead of every transform in this table; the pre-check table has already run and `flow` reads its output".
- Kind: DOC / WORDING
- Size: FIXUP
- Checked: checks_schedule.rs:130-172 and program_run.rs:109-139 read. Certainty 60%.

### 6. `FieldWriters::is_a_release` is a second taxonomy of release statements, parallel to axle_hir
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/caller_reach/field_writers.rs:224-239; callers at field_writers.rs:202, reach.rs:223, view_life.rs:151.
- What is rotten: a hand-written `matches!` over release variants, as an associated function on `FieldWriters`, which does not own the statement. axle_hir already classifies statements (`stmt/effects/side_effect.rs`, `released_object.rs` with `released_object()`, `released_storage()`, `dropped_by_hand()`). The two lists are not checked against each other.
- Why it will hurt: a new release variant added to axle_hir's classifier is missing here, and a view survives a release it should have counted.
- Do this instead: `HirStmtKind::releases_storage(&self) -> bool` in axle_hir, next to `released_storage`; the three readers call it; delete `FieldWriters::is_a_release`.
- Kind: LAYER / DUPLICATE (CONV-041)
- Size: OWN COMMIT (axle_hir plus caller_reach)
- Checked: field_writers.rs read; released_object.rs:49-105 and side_effect.rs:57 read; findery divergence query returned the same pair. Certainty 75%.

### 7. `final_exit/effects/statements.rs` keeps a third list of release variants, and arms 111-128 are unreachable for the names they list
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/effects/statements.rs:95 (`if let Some(released) = stmt.kind.released_storage()` returns first), lines 111-128 (the arm naming `Return | Throw | Free | FreeArray | CloseStdlibHandle | DropOwnedObject | DropTraitObject | DropArray | StringFree | MutexDestroy | CancelFutureHandle | StackDtor | DropEnumPayload | DropClosureEnv | ArrayFill | ArrayCopy | ArrayMove | NestedItem`).
- What is rotten: `released_storage()` already catches `Free`, `FreeArray`, `DropOwnedObject`, `DropTraitObject`, `DropArray`, `CloseStdlibHandle` (axle_hir released_object.rs:49-58, :8-24). So those names in lines 111-128 are dead. `StringFree`, `MutexDestroy`, `CancelFutureHandle`, `StackDtor`, `DropEnumPayload`, `DropClosureEnv` are not releases of a whole object to this walk, and no comment says so. The list also repeats the `nested` list at lines 37-71 almost line for line (findery duplicates: 0.88).
- Why it will hurt: the next reader takes the arm as "this is how a free is walked" and changes it, and the change does nothing. The skipping of `StringFree` and `StackDtor` is invisible because the list looks complete.
- Do this instead: delete the dead names from the `straight` list and say once, in the arm, that the rest are not releases of a whole object and are walked for their operands.
- Kind: UNREADABLE / LAYER
- Size: FIXUP
- Checked: statements.rs read (production part); released_object.rs read. Certainty 85% on the dead arms, 60% on the "silent skip" reading.

### 8. `final_exit::observe` rebuilds the ownership facts that the schedule already holds
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/mod.rs:33-35 (`OwnershipFacts::build(program)` and `ProgramCallees::solved_returns(program, &facts)`), run from pipeline/program_run.rs:288-294.
- What is rotten: this is a full ownership build, run again only to write journal lines. The schedule's own build in `ownership::check` is not kept, and the other builds in this family were already reported in report 2.
- Why it will hurt: the journal is on for every verbose build, and it doubles the ownership cost of the blocking check for a recorder that no build needs.
- Do this instead: pass the facts from the schedule (a value on `XformInputs`, or a stamped table), or let the caller build them only when `recording()` is true (the gate already sits at the top of `observe`).
- Kind: DUPLICATE / perf (work rebuilt per pass)
- Size: OWN COMMIT
- Checked: final_exit/mod.rs:27-40 read; program_run.rs:288-294 read. Certainty 80% that it is a second build; cost not measured (not allowed to run).

### 9. `synth_destructors` writes `ClassFacts::dtor` and `ClassFacts::finalization` bare, with no setter (CONV-040)
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/stamp.rs:59 (`facts.dtor = origin;`) and :151 (`facts.finalization = verdict;`). `git grep` of crates/0-base/axle_hir for `fn set_dtor` and `fn set_finalization` finds nothing. The comment at stamp.rs:145-149 explains the write as serving the schedule observer, not the invariant.
- What is rotten: CONV-040 says a fact a pass concludes is written through `set_<fact>`. These two are written bare, and the stated reason is tooling (the observer compares programs before and after).
- Why it will hurt: a second pass writing `dtor` can do so without anyone finding it by `git grep set_dtor`. The `finalization` write has an `if !=` guard that only the observer needs.
- Do this instead: `ClassFacts::set_dtor(origin)` and `set_finalization(verdict)` in axle_hir `program/facts/class_facts.rs`, beside `set_sharing` (line 118 is the model). The change guard moves into `set_finalization`, stated once.
- Kind: LAYER (CONV-040)
- Size: FIXUP (new setters, no behaviour change)
- Checked: stamp.rs:30-155 read; class_facts.rs setter list read (`set_sharing`). Certainty 85%.

### 10. `synth_destructors::run` is an 80-line function doing eight jobs in sequence
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/mod.rs:95-174.
- What is rotten: payload decision, teardown set, runtime teardowns, plans, tails, body build, push, class teardown fns and the stamp all sit in one function. Each step already has a module, and `run` does not use them as named steps.
- Why it will hurt: a reader cannot find where one step ends, and a change that reorders two steps passes review because the steps are not visible.
- Do this instead: `run` becomes a list of named steps, each a function that takes and returns one value (`decide_payloads`, `closed_teardowns`, `plan_destructors`, `build_bodies`, `publish`).
- Kind: UNREADABLE
- Size: FIXUP
- Checked: mod.rs:95-174 read. Certainty 90%.

### 11. `Target::Anybodys` and `Doers` are names that do not say what they count
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/caller_reach/field_writers.rs:38-65 (`Target`, `Doers`), reach.rs:37-47 (`Releasing`).
- What is rotten: `Anybodys` is a playful word for "an object that may be anybody's", and every reader must decode it. `Doers` names nothing a reader can check; the three-sentence doc above it is the name failing.
- Do this instead: `Target::AnyObject`; `Doers` becomes `StoringAnyObject` / `StoringOwnObject` tables.
- Kind: WORDING
- Size: FIXUP
- Checked: field_writers.rs:38-65 read. Certainty 85%.

### 12. `synth_destructors` runtime dispatch skips a base that is not a `Class` while the chain finder accepts it
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/runtime_class.rs:76-79 (`let HirTypeDef::Class { name, span, .. } = program.type_def(base) else { return None; };`); teardown_set.rs:129-143 (`bases_owning_a` takes any base in `base_chain` with `class_facts()`); teardown_set.rs:182-190 (`layout_of` treats `Exception` like `Class`).
- What is rotten: the dispatcher silently skips an exception base that `bases_owning_a` has just listed as owning storage. The `else { return None }` is a refusal with no journal line and no comment saying an exception base cannot take a dispatcher.
- Why it will hurt: a subclass of an exception base that owns a field may be torn down through the base without the dispatch that runs the subclass cleanup. Not confirmed: I did not verify that an exception can be a base with owned fields.
- Do this instead: match `HirTypeDef::Class { … } | HirTypeDef::Exception { … }` the way `layout_of` does, or make `bases_owning_a` filter on the same shapes, and make the refusal explicit.
- Kind: BUG (silent refusal; unconfirmed)
- Size: OWN COMMIT (with a sample if it reproduces)
- Checked: runtime_class.rs:58-90 and teardown_set.rs:129-190 read. Certainty 45%.

### 13. `field_cleanup_stmt_over`'s enum arm answers a no-op statement when the field is not a local
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/field_cleanup.rs:370-379 (`ReleaseShape::Enum(enum_ty) => match field_expr.reads_local() { Some(local) => DropEnumPayload, None => HirStmtKind::Expression(field_expr) }`).
- What is rotten: a `None` releases nothing, and the statement is a bare expression, so the payload leaks with no diagnostic. The live callers route around it: `field_cleanup_stmts_with_receiver` sends `Enum` to `enum_payload_release` (field_cleanup.rs:237), and `snapshot.rs:62` passes a local. The arm is unreachable today but is written as a valid answer.
- Do this instead: take the `LocalId` as a parameter in the enum case, or return a typed refusal.
- Kind: UNREADABLE / BUG (latent)
- Size: FIXUP if the signature change stays local to the two callers
- Checked: field_cleanup.rs:236-247 and 294-381 read; snapshot.rs:40-66 read. Certainty 50% that it is a problem today; 90% that it reads as a valid answer.

### 14. `field_cleanup::is_owned_heap_field` answers with an empty registry, and says so only in a doc block
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/field_cleanup.rs:174-183 (`is_owned_heap_field` builds an empty `destructors` set and an empty `types` slice), used by teardown_set.rs:98.
- What is rotten: the predicate answers as though no user type has a destructor. The doc block at field_cleanup.rs:153-171 explains that the caller closes the loop, but the function itself carries no sign of it.
- Do this instead: take the registry as an argument, or name the function for what it answers (`owns_heap_without_registry`).
- Kind: WORDING / LAYER
- Size: FIXUP
- Checked: field_cleanup.rs:153-183 read. Certainty 60%.

## Coverage

Findery, per folder (intents actually run; the brief asked for at least four each, and several folders got fewer, so this is a shortfall):
- hir_checks/ownership/final_exit: doc-sync, divergence, similar (3); duplicates (1).
- hir_checks/ownership/flow + hir_checks/flow: usage, similar (2); duplicates (1).
- memory/caller_reach: divergence, usage, doc-sync, similar (4); duplicates (1).
- memory/synth_destructors: divergence, usage, doc-sync (3); duplicates (1).
- memory/own_arg_temps: similar, doc-sync (2); duplicates (1).
- memory/owning_tuples: similar, doc-sync (2); duplicates (1).
- memory/string_acquire: similar, doc-sync (2); duplicates (1).
- memory/string_array_release: doc-sync, usage (2); duplicates (1).
- memory/escape: usage, divergence, similar, doc-sync (4); duplicates (1).
- memory/unzeroed_alloc: similar, doc-sync (2); duplicates (1).
- dispatch/param_passing: divergence, usage (2); duplicates (1).
- concurrency/machine_lowering: similar, doc-sync, usage (3); duplicates (1).
- pipeline + transforms_schedule: divergence, doc-sync (x2), usage (4); duplicates (1).

Files read in full (production part, `#[cfg(test)]` cut):
- caller_reach/{mod, field_writers, name_lives, reach, view_life}.rs.
- synth_destructors/{mod, plan, runtime_class, teardown_set, stamp, field_payloads, explicit_tail, enum_teardown, field_cleanup}.rs. Not read: owned_string_fields.rs (591 lines), shared_slots.rs (354).
- own_arg_temps (committed): {mod, emptied_slot, filled_in_place, held_handles, held_views, in_place, opened_block, super_args, unnamed, operands}.rs. Not read: own_arg_temps/operand.rs.
- hir_checks/ownership/final_exit/{mod, solve}.rs and effects/{flags, mod, model, statements, values}.rs: read.
- hir_checks/ownership/flow/walk/{mod, stmt, branches, expr}.rs, gifts.rs, one_site.rs: read.
- pipeline/{checks_schedule, program_run, whole_order, mod}.rs: read.
- transforms_schedule/{mod, pre_check, post_check}.rs: read.

Files NOT opened (the brief asked for these in full; they were not):
- hir_checks/ownership/flow: transfers.rs (397 lines), tracker.rs, state.rs, binding_state.rs, binders.rs, diagnostics.rs, transition_right.rs, field_chain.rs, element_views.rs, explicit_drops.rs, mod.rs, dependents/{mod, sources}.rs.
- hir_checks/flow: definite_assignment/{collect, mod}.rs, bool_condition.rs, break_continue.rs, reachable_return.rs, bare_return.rs.
- hir_checks/ownership/closeable_check/flow/{expressions, loops}.rs.
- memory/string_array_release (419 lines), memory/string_acquire (843 lines), memory/owning_tuples.rs (276 lines): not read.
- memory/escape (5870 production lines): only mod.rs and handover/{stamp, entry, joined_tasks/mod, flow} read in an earlier pass. The rest, including arena/, owned_stack.rs, owned_arena.rs, collector/, parked_receiver, not read.
- memory/unzeroed_alloc (976 lines): not read (only two function headers in local_uses.rs).
- dispatch/param_passing (653 lines): not read.
- concurrency/machine_lowering (4909 lines): not read; only the NodeBuilder and `name` duplicates seen through findery.
- Tests and `*tests*.rs` files: not read.

So the reading the coordinator asked for is about a third done. The big folders (escape, machine_lowering, flow, unzeroed_alloc, param_passing) need another pass.

## Pre-existing at base 068a26272b (one line each, not branch faults)

- `blocking_checks` table is named "checks" but holds rewriting transforms, including `drop_insertion` and `own_arg_temps` (pipeline/checks_schedule.rs:132-364; docs/internal/sema/tree.md:111-136 says so).
- `upgrade_string_array_releases`, `drop_unemittable_bodies`, `machine_lowering` run outside any table (pipeline/program_run.rs:121-128, 238-266); the allowlist in tools/watchdogs/check_pass_is_scheduled.sh says so.
- `run_pre_check`, `run_post_check`, `run_schedule` (transforms_schedule/mod.rs:147-197), `run_blocking_checks` (checks_schedule.rs:367-383) and the `pre/post/order_specs` triplet repeat one shape (findery 0.86-0.95).
- `drop_unjudged_bodies` and `drop_unreached_bodies` are near-copies (program_run.rs:186-230, findery 0.92).
- `LogicBinary` in the ownership flow walks `rhs` unconditionally, meeting nothing with the skipped path (walk/expr.rs:191-194). It over-reports a move on a path that does not take it, so a valid program may be refused; the direction is conservative. Not built.
- `loop_jumps.close().unwrap_or_default()` (walk/branches.rs:107) and `deferred_frames.pop().unwrap_or_default()` (walk/mod.rs:43): an imbalance would silently lose every `break`.
- `escape/mod.rs` doc still says "Two passes over the shared `OwnershipFacts`" (line 3) while each pass builds its own; the branch trimmed the file (-57) and left the line. Reported in report 2 (finding 4), not repeated.
- The flow walk charges only `Free` as a release (walk/stmt.rs:66-69); `DropOwnedObject`, `DropArray`, `FreeArray`, `StringFree`, `CloseStdlibHandle` go through `walk_stmt` uncharged (walk/stmt.rs:209-228). The walk runs after pre-check, which writes `DropOwnedObject` into synthesised destructors. Not built; certainty 40% of a consequence. The branch changed walk/stmt.rs by only +5/-1, so whether this is branch-authored is not settled.
- `string_array_release` runs outside both schedules (pipeline/program_run.rs:265-267); docs/internal/sema/transforms/overview.md:432-436 admits it.

## Searches run

findery: duplicates on the 13 folder groups above; search with intents doc-sync, divergence, similar and usage as listed per folder (about 50 search calls, 2 to 4 per folder).
Git (read only): `git diff --numstat 068a26272b HEAD` per folder, to separate branch-authored from base; `git show 068a26272b:<file>` for escape/mod.rs; `git grep` for `set_dtor` and `set_finalization` (none); `released_storage()` callers.
