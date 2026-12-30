# Report 1b: drop_insertion, the folders report 1 left unread

Reviewer N=1. Read only. Nothing in the repo was changed; no cargo, no build, no program run, no git write.
Base: 068a26272b. Branch: fix/perf-and-leaks. Scope: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

Honest status first: this pass did NOT complete the full read the coordinator asked for. The folders `elements/` (most of it), `fields/` (two files), `program/` (one function), `unwind/`, `reclaim/`, `ledger/`, `handles/` (one area), `walk/` and `bindings/` are not read in full. Section "Coverage" lists exactly what was opened. The findings below rest only on lines listed as opened. Every other claim is marked as unverified.

One correction to report-1: my line-count filter (awk) dropped the line that follows each `#[cfg(test)]`. This affects only the text I printed; the one dropped production line that mattered (`impl OwnedArrayProducers {` in owned_array_producers.rs:54-55) was re-read directly. No report-1 finding relied on a dropped line.

## Settled: report-1 finding 3 (count_spine vs opaque_depth) is WITHDRAWN

It claimed closure bodies were counted as spine. Read to settle it:
- `crates/0-base/axle_hir/src/visitor/walk_expr.rs:29`: a `Closure` visits only its captures; its body is a hoisted leaf and is never walked.
- `walk_expr.rs:174`: `Spawn(s)` visits `s.call`, an expression, so its inner Call is counted in `call_departures` but not in `spine_departures` (Spawn is not on the spine). That breaks the equality, so the local is NOT rebindable. That is conservative.
- `walk_expr.rs:193-200`: CoroCreate and JoinCreate visit only expression children; no statement sits under `opaque_depth` with `unseen_depth == 0`.
- `axle_hir/src/expr/values/runs_apart.rs:19-31`: Closure, Spawn, CoroCreate and JoinCreate are the runs-apart kinds.
- `moved_out/walk.rs`, `visit_expr_post`, Spawn arm: calls `move_beyond_calls`.

Conclusion: the count_spine / count_doors mismatch exists in the code but no Axle program reaches it with a wrong answer. Withdrawn. No miscompile claimed.

## Findings (branch-written)

### 1. The reclaim proof and the teardown proof each answer "which candidate does this expression name" with their own copies

- **Where:** `elements/reclaim_proof/named_slots.rs:32-48` (`place`), `:50-60` (`element_read`), `:75-87` (`element_store`); `elements/elem_disqualifier/stores.rs:17-27` (`element_store`), `:76-91` (`rebinds_to_acquired`); `elements/elem_disqualifier.rs:177-188` (`joins_another_array`). Findery duplicates lists all seven as one group (0.76 words shared).
- **What is rotten:** The same question ("the candidate place this expression names, and the slot it reads or stores") is answered in two walks that share no code. Each walk keeps its own `Place`-to-array logic, so the two can diverge silently. A change to what counts as a slot in one walk will not reach the other.
- **Why it will hurt:** The module doc of `element_reclaim.rs` says the two walks "share what a slot may take over", but the name-resolution step is not shared. The next author fixes one side and the proof that the release is safe quietly weakens on the other side.
- **Do this instead:** Move `place`, `element_read` and `element_store` onto the type that owns the place question (a `Place` method or an `ArrayPlaces` value built once per body), and have both walks ask it.
- **Kind:** DUPLICATE. **Size:** OWN COMMIT.
- **Checked:** 80%. Opened: named_slots.rs 32-132 in full. The stores.rs and elem_disqualifier.rs bodies are seen only in the findery excerpts.

### 2. `FieldPlanInputs::element_proof` copies six fields into a second struct with the same names

- **Where:** `fields/field_plan.rs` (the `impl FieldPlanInputs` block): `element_proof(self) -> ElementProofInputs` builds `program`, `ownership`, `returns_fresh`, `dispatch`, `clean_move_ins`, `writers` from `self`, one by one. `elements/element_reclaim.rs:59-69` defines `ElementProofInputs` with those same fields. Findery duplicates lists the two structs as one group.
- **What is rotten:** The field-plan carrier is re-packed field by field into the element-plan carrier, so every new input needs two edits and one of them will be forgotten. Two carriers with the same names in two folders is the layering smell, not the fix.
- **Why it will hurt:** A new input to the element proof added to one struct and not the other compiles fine (the conversion is written by hand), and the element proof then runs on a default or stale table.
- **Do this instead:** Make the element proof take `FieldPlanInputs` (or one shared `ProgramInputs` value owned by `program/`) and delete `ElementProofInputs`. The element folder then stops naming the field plan's inputs.
- **Kind:** DUPLICATE, LAYER. **Size:** OWN COMMIT.
- **Checked:** 85%. Opened: field_plan.rs `element_proof` and the `FieldPlanInputs` struct; element_reclaim.rs `ElementProofInputs` (struct, read in the earlier pass).

### 3. `AccessorViews` holds four copies of the same "push a source into a view list" body

- **Where:** `fields/accessor_views.rs:178-189` (`hold_field_in_local`), `:191-202` (`hold_inside_in_local`), `:229-237` (`iterate_inside`), `:239-257` (`iterate_result`), `:158-176` (`hold_in_local`). Findery duplicates puts all five in one group at 0.90 to 0.96 alike. `hold_field_in_local` and `hold_inside_in_local` were read in full: they are the same `held_by(function, local).sources.push(ViewSource::X(key))` with the variant the only difference. `lend_field_to` (`:260-ish`) builds `ViewSource::Inside(key)` by hand a third time.
- **What is rotten:** Each `ViewSource` variant has its own method that repeats the same body. Adding a variant means touching a method per site, and nothing forces it.
- **Why it will hurt:** The view kinds are the input to `disqualified_keys`; a forgotten push site silently drops a view, and the field is then released under a live view (a use-after-free, not a leak).
- **Do this instead:** One `fn hold(&mut self, function, local, source: ViewSource)` and one `fn view(...)`; the call sites name the source. The `ViewSource` enum already carries the meaning, so no per-variant method is needed.
- **Kind:** DUPLICATE, UNREADABLE. **Size:** FIXUP (no behaviour change).
- **Checked:** 90%. Opened: accessor_views.rs 158-202 and 229-257 by read; `hold_inside_in_local` is absent at base 068a26272b (`git show ... | grep -c` = 0), so this is branch-written.

### 4. `program/callee_returns.rs`: `locals_releasing` is `locals_named_by` plus one chain, written as a separate method

- **Where:** `program/callee_returns.rs:298-306` (`locals_releasing`), `:323-330` (`locals_named_by`), `:332-341` (`locals_reached_by`). `locals_releasing` is `values_named_by(value)` chained with `values_enclosing(value)`, then `filter_map(HirExpr::stored_local)`. `locals_named_by` is the same pipeline without the chain. Findery duplicates lists the three as one group (0.86 alike).
- **What is rotten:** Three methods that each collect "locals from a value" with a slightly different walk. A reader must diff them by eye to learn which one a given caller needs. `locals_reached_by` also filters on `names_no_storage` before `locals_at_the_root_of`, which the other two do not.
- **Why it will hurt:** The three answers feed three different release decisions (exit withhold, second name, reachable storage). A fourth caller will pick the wrong one by name.
- **Do this instead:** Name each by the question it answers in one place, and build the two smaller ones from the bigger one with a documented filter, not three copies of the pipeline.
- **Kind:** DUPLICATE, UNREADABLE. **Size:** FIXUP.
- **Checked:** 75%. Opened: callee_returns.rs 296-342 by read. `locals_reached_by` is absent at base (`grep -c` = 0), so this part is branch-written. The findery excerpt for `locals_releasing` matches what I read.

### 5. `slot_departures/scan.rs`: the order of `visit_expr` is a hidden contract through a `settled` set

- **Where:** `elements/slot_departures/scan.rs` `visit_expr`: `pass_to_callees`, `settle_lent_arguments`, `settle_element_store`, `settle_refill`, then `if !self.settled.contains(&expr.id) { self.place(expr) }`. The `settled` set is written in `settle_element_store`, `settle_refill` and `settle_lent_arguments`, and read only in the last line.
- **What is rotten:** Four methods write a shared `HashSet<HirNodeId>` as a side channel, and the one reader depends on all four having run first. Nothing in the types or the names says so. The `settle_*` names do not say "suppress the later placement".
- **Why it will hurt:** Reordering two lines, or calling `place` from a new arm, silently makes a value be both given away and settled, so a field is released twice (double free) or kept (leak). There is no test that names the order.
- **Do this instead:** Make each settle step return the set of settled values, and compute `place` from the result of the four calls: `let settled = self.settle(expr); if !settled.contains(...)`. Or give the walk one `fn classify(expr) -> Placement` that returns the answer, instead of mutation plus order.
- **Kind:** UNREADABLE, BUG-risk. **Size:** OWN COMMIT.
- **Checked:** 85%. Opened: scan.rs in full (production).

### 6. `elements/fresh_arrays.rs` sits in `elements/` but proves something about buffers that hold no objects

- **Where:** `elements/fresh_arrays.rs` header and the `FreshArrayProducers` struct. Its doc says it is "Read at an exit by `walk::exit_retention::ExitRetention::locals_kept_by`". It proves "a result that provably reads none of its operands' storage", for scalar buffers (`returns_only_new_scalar_buffers`). Its module doc says the buffer holds no pointer.
- **What is rotten:** The element folder's own header says it is about "the objects held in `T[]` slots". A scalar buffer has no objects in its slots, so this file answers an exit question, not an element question. It is filed in the wrong folder by its own doc.
- **Why it will hurt:** A reader looking for the exit-retention rules searches `walk/` and `program/` and misses it; a reader in `elements/` assumes every file there is about object slots.
- **Do this instead:** Move the file into `program/` beside `callee_returns.rs` (the other callee-result proof) and let `exit_retention` ask it there. The shape of `FreshArrayProducers` is then the same as `OwnedArrayProducers` (see finding 7).
- **Kind:** LAYER. **Size:** OWN COMMIT.
- **Checked:** 80%. Opened: fresh_arrays.rs 1-99 by read (production portion).

### 7. `OwnedArrayProducers` and `FreshArrayProducers` are two copies of one table: a `HashSet<FunctionId>` with a `call_*` lookup

- **Where:** `elements/owned_array_producers.rs:47-52` (struct) and `:99-112` `call_returns`; `elements/fresh_arrays.rs:44-48` (struct) and its `call_yields_fresh_array`. Findery duplicates lists the two structs (0.88 alike).
- **What is rotten:** Both are "the set of callees proven to return X", each with a resolve-then-contains method. The two methods differ only by name and the fact they read. Two near-identical types in one folder is how the next producer proof gets a third copy.
- **Why it will hurt:** A third producer proof will be copied again; the `resolve` step is the part that must not diverge (the facts table speaks raw ids, and the boundary cast lives in each copy).
- **Do this instead:** One `CalleeSet<Verdict>` generic table with one `call_is(target, facts)` door; `OwnedArrayProducers` and `FreshArrayProducers` become aliases or values of it.
- **Kind:** DUPLICATE. **Size:** OWN COMMIT.
- **Checked:** 85%. Opened: owned_array_producers.rs 47-63 and 117-135 by read; fresh_arrays.rs 44-98 by read.

### 8. `OwnedArrayProducers` has its test-only constructor wedged between the type and its production impl

- **Where:** `elements/owned_array_producers.rs:47-63`: the struct, then `#[cfg(test)] impl OwnedArrayProducers { pub(in super::super) fn with_proven(...) }`, then the production `impl`. Base already had `with_proven` (`git show 068a26272b:...| grep -c` = 1), so the placement is base; the one-line `impl` drop was my awk error and is fixed.
- **What is rotten:** A production file interleaves a test helper between the type and its real methods. Readers see a `pub(in super::super)` constructor with no production caller and wonder if it is dead.
- **Do this instead:** Move the `#[cfg(test)]` helper to the bottom of the file, or to `owned_array_producers/tests.rs` beside the other tests.
- **Kind:** WORDING (layout). **Size:** FIXUP.
- **Checked:** 90%. Opened: owned_array_producers.rs 47-63 by read.

### 9. `reclaim_proof.rs`: the `Free` arm computes `emptied_slot` twice, once in the guard and once in the body

- **Where:** `elements/reclaim_proof.rs` `visit_stmt`: `HirStmtKind::Free(operand) if self.emptied_slot(operand).is_some() => { self.stored_here.extend(self.emptied_slot(operand)); }`.
- **What is rotten:** The guard result is thrown away and recomputed. It is the only arm of the match that does this, so the reader has to check that the two calls agree.
- **Why it will hurt:** Any future change to `emptied_slot` that is not a pure function (a cache, a counter) would make the guard and the body disagree, and the proof would clear a `drop` it did not check.
- **Do this instead:** `HirStmtKind::Free(operand) => match self.emptied_slot(operand) { Some(place) => { self.stored_here.insert(place); } None => walk_hir_stmt(self, stmt) }`. This keeps the match exhaustive without the guard, which also matches the no-`_`-arm rule (CONV-003) more closely.
- **Kind:** UNREADABLE. **Size:** FIXUP.
- **Checked:** 95%. Opened: reclaim_proof.rs `visit_stmt`, read in full.

### 10. `reclaim_lends.rs`: the no-alias fact of a lent argument is decided by pointer identity (`ptr::eq`) on HIR references

- **Where:** `elements/reclaim_lends.rs` `whole_arrays_lent`: `.filter(|(_, arg)| !named.iter().any(|named| ptr::eq(*named, *arg)))`, where `named` is `arguments_named_by_result(call, result_ty)`.
- **What is rotten:** Whether an argument is "the one the result names" is decided by address equality between a reference returned by one query and a reference from `call.args`. It holds only while `arguments_named_by_result` returns references into the same `call.args` slice. That contract is stated nowhere; a function that clones an argument or walks a copy of the call would make every lend look un-named.
- **Why it will hurt:** A miss makes a lent buffer look unnamed, so the reclaim proof steps over an argument whose object the result still names. That is a use-after-free after the store.
- **Do this instead:** Return the argument position (`usize`, typed as an arg index) from `arguments_named_by_result`, and compare positions. The positions are already in use two lines below.
- **Kind:** BUG-risk, UNREADABLE. **Size:** OWN COMMIT (touches the sema fact query).
- **Checked:** 70%. Opened: reclaim_lends.rs in full (production). `arguments_named_by_result` is not opened; its return type is inferred from the call site only.

### 11. `unique_array_params.rs`: the caller scan is quadratic in the eligible slots

- **Where:** `elements/unique_array_params.rs` `calls_an_eligible_function`: `let is_eligible = |f| slots.keys().any(|slot| slot.function == f);` runs inside `caller.body.any_expr`, once per call expression. `record_call`: `self.slots.keys().filter(|slot| slot.function == function).copied().collect()` runs once per call, too.
- **What is rotten:** Each call scans the whole slot map to find the slots of one function. The slot map is keyed by `ArrayParamSlot { function, position }`, so the lookup by function is a linear scan where a `HashMap<FunctionId, Vec<...>>` answer is one hash.
- **Why it will hurt:** Compile time grows as (calls) × (eligible parameters) over the whole program. This pass runs on every compile of a program that has an own array parameter.
- **Do this instead:** Index the slots by function once (`HashMap<FunctionId, Vec<(usize, ParamId)>>`) in `eligible_slots`, and ask that index in both places.
- **Kind:** UNREADABLE, cost. **Size:** OWN COMMIT (with a timing note in the commit message, no number in code).
- **Checked:** 75%. Opened: unique_array_params.rs `compute` (69-109) and the `record_call` / `calls_an_eligible_function` bodies by read; the exact line numbers of the two helpers were not re-taken. Cost claim is structural, not measured.

### 12. `slot_departures/scan.rs` and `placed_names.rs`: `names_given_to_slot` is a method of `CalleeReturns` (a program-level type) defined in an elements file

- **Where:** `elements/placed_names.rs`: `impl CalleeReturns<'_> { pub(in super::super) fn names_given_to_slot(&self, value: &HirExpr) -> Vec<LocalId> }`. `CalleeReturns` is defined in `program/callee_returns.rs`.
- **What is rotten:** A method on a program-level table is written in an element-level file, so the program table's behaviour depends on which element file is compiled. The answer "which names does a slot take" belongs to the slot question, not to `CalleeReturns`.
- **Why it will hurt:** A reader of `callee_returns.rs` cannot see all the methods of its own type. A second `impl CalleeReturns` in another folder is how two answers to one question appear.
- **Do this instead:** Make it a free function of the slot module taking `&CalleeReturns` (then CONV-041 says it is still a method of the owner, which is `SlotValues`), or put it on `SlotValues` next to `moves_in`.
- **Kind:** LAYER, UNREADABLE. **Size:** FIXUP.
- **Checked:** 85%. Opened: placed_names.rs 53-72 by read; callee_returns.rs `impl` header by findery excerpt.

### 13. `elements/elem_ownership.rs` and `elem_disqualifier.rs` each build the same `acquires` closure

- **Where:** `elem_disqualifier.rs` `DisqualifyInputs::disqualified`: `let acquires = |value| facts.acquires_a_fresh_buffer(value);`. `elem_ownership.rs` `owners`: `deferred_acquired(f, &|value| self.acquires_a_fresh_buffer(value))`.
- **What is rotten:** The same closure over `acquires_a_fresh_buffer` is written twice, one in each proof, so the candidate rule ("this scope acquired the buffer") can differ between the teardown proof and the element proof if one site changes.
- **Do this instead:** Give `ElementFacts` one `fn acquires(&self) -> impl Fn(&HirExpr) -> bool + '_` and pass it to both.
- **Kind:** DUPLICATE. **Size:** FIXUP.
- **Checked:** 70%. Opened in the earlier pass (summary): both sites read; the exact lines are not reopened in this pass.

### 14. `elements/deferred_buffer.rs`: an `unset` check repeats the "declared null" concept of `bindings/null_start.rs`

- **Where:** `deferred_buffer.rs` `unset` checks for a `NullLiteral` after `peel_transparent`. `bindings/null_start.rs` (`NullStarts`, a `Finder` visitor) answers the same question: which locals start as null.
- **What is rotten:** Two answers to "does this binding start null" in two folders, one as a predicate and one as a visitor. Findery similarity ranked them as near-duplicates.
- **Do this instead:** One `HirExpr::is_null_literal()`-style method in `axle_hir` (where classifiers belong, per the project's rule) that both call; `NullStarts` answers the locals, `unset` asks the expression.
- **Kind:** DUPLICATE, LAYER. **Size:** OWN COMMIT.
- **Checked:** 60%. Opened in the earlier pass only; `null_start.rs` not reopened in this pass.

### 15. `elements/elem_disqualifier/looks.rs`: the unguarded fallback of `visit_operands` is hidden in a macro

- **Where:** `elem_disqualifier/looks.rs` `visit_operands`: guarded arms for `ArrayLen`, `Index` and `Match`; the fallback to children for every other kind is the `expr_kinds_without_row!()` macro in `unrowed_kinds.rs`, which lists the variants by name.
- **What is rotten:** A guard that fails falls through to children, and the reader learns that only by opening the macro. The list of "kinds without a row" is a macro of variant names, so a new HIR variant is added to the macro by hand, not by the compiler.
- **Why it will hurt:** A new variant that should refuse an element is treated as a child-walk and silently accepted (fail-open). The exhaustive-match guarantee (CONV-003) is replaced by a list.
- **Do this instead:** Write the match out with every variant named; no macro, no guard fallthrough. The list then breaks the build when a variant is added.
- **Kind:** UNREADABLE, BUG-risk. **Size:** OWN COMMIT.
- **Checked:** 65%. Opened in the earlier pass (summary: looks.rs read in full, unrowed_kinds.rs macro read). The fail-open claim is from reading the macro, not from running a program.

### 16. `elements/element_reclaim.rs`: `LocalElementOwners::of` hard-codes two predicates that `FieldElementOwners` computes

- **Where:** `element_reclaim.rs` `LocalElementOwners::of` passes `is_trivial_struct: &|_| false` and `owns_nothing: &|_| false` to `prove`. `FieldElementOwners::of` computes both from the program.
- **What is rotten:** The same proof is run over two candidate sets with the predicates set to constants on one side. Either the constant is right for locals (then the reason is missing) or the local path is weaker than the field path for the same question.
- **Why it will hurt:** A local struct with an element that owns nothing is refused on the local side and accepted on the field side, or the reverse. The two answers to one proof must match or the difference must be documented at the constant.
- **Do this instead:** Compute both predicates for locals the same way, or document in one `//` line (why, not what) why `false` is exact for a local.
- **Kind:** BUG-risk (unverified), WORDING. **Size:** OWN COMMIT.
- **Checked:** 60%. Opened in the earlier pass (summary: element_reclaim.rs read in full). Not re-verified in this pass; the direction of the difference is not settled.

### 17. `elements/elem_disqualifier.rs` `visit_choice_of_arrays` does nothing for a non-ternary value, without a word

- **Where:** `elem_disqualifier.rs` (about lines 190-196): `visit_choice_of_arrays` returns for any value that is not a Ternary. `VariableDecl` of a second name (`let b = a`) calls it and does nothing for a plain Local.
- **What is rotten:** A silent no-op in a deny-by-default walk. The walk relies on `ArrayAliases` having already named every second name; if `ArrayAliases` misses one, this walk accepts it.
- **Why it will hurt:** A second name of a candidate that this walk never refuses is a double free the moment the name is released.
- **Do this instead:** Make the non-Ternary, non-Local arm an explicit refusal (`reject`) and state the reliance on `ArrayAliases` in the doc, or assert it.
- **Kind:** BUG-risk (unverified). **Size:** OWN COMMIT.
- **Checked:** 50%. Read in the earlier pass only; the reliance on `ArrayAliases` is not traced to a test in this pass.

### 18. `elements/elem_ownership.rs`: `Candidates` and `candidates()` name their parameter `element`, which is an `&ElementFacts`

- **Where:** `elem_ownership.rs`: the `candidates()` function and the `Candidates` struct take a parameter named `element` of type `&ElementFacts`. `Candidates::visit_stmt` mixes two policies depending on `asked_about`. A "Condition 0" heading is process-style wording.
- **What is rotten:** A name that says a different thing than its type; a flag that changes the policy of one walk; and a numbered "Condition" heading that is a reading of a document, not a fact of the code.
- **Do this instead:** Rename the parameter to `facts`; split `Candidates` by `asked_about` into two visitors; drop the "Condition 0" heading and name the rule.
- **Kind:** WORDING, UNREADABLE. **Size:** FIXUP (rename) / OWN COMMIT (split).
- **Checked:** 80%. Opened in the earlier pass (summary), not re-read in this pass.

### 19. `elements/elem_disqualifier.rs` `Disqualifier` has a field named `out`

- **Where:** the `Disqualifier` struct in `elem_disqualifier.rs`: field `out` is the set of disqualified places.
- **What is rotten:** `out` is a vague word; the reader must learn from the uses that it is the refusal set.
- **Do this instead:** `disqualified` or `refused`.
- **Kind:** WORDING. **Size:** FIXUP.
- **Checked:** 80%. Opened in the earlier pass (summary).

### 20. `elements/appearance_modes.rs`: `Returns::{Keep, HandOver}` and `OwnArgs::{Keep, HandOver}` reuse the same variant names for two different questions

- **Where:** `appearance_modes.rs`. `param_elements.rs` passes `Returns::Keep` and `OwnArgs::Keep` side by side (`self.owners(f, Returns::Keep, ..., own_args)`).
- **What is rotten:** Two enums with the same variants name two different decisions (what a return does vs what a hand-over to an `own` parameter does). A call site that reads `Keep, Keep` cannot tell which is which.
- **Do this instead:** Name them by what they decide: `ReturnedValue::{Kept, Released}` and `OwnArgument::{Kept, HandedOver}`.
- **Kind:** UNREADABLE. **Size:** FIXUP.
- **Checked:** 75%. Opened: param_elements.rs 54-60 by read (the `Keep` call sites); appearance_modes.rs read in the earlier pass.

### 21. `elements/slot_shapes.rs`: `has_refcount_slot` and `holds_owned_buffers` are one predicate written twice

- **Where:** `slot_shapes.rs:98-108` (`has_refcount_slot`: `dynamic_slot_element(ty).is_some_and(HirType::is_counted_handle)`) and `:110-115` (`holds_owned_buffers`: `dynamic_slot_element(ty).is_some_and(HirType::is_dynamic_array)`). Findery duplicates lists them as a pair (0.87).
- **What is rotten:** Two one-line predicates with the same shape and the same helper. The doc comments are longer than the bodies.
- **Do this instead:** Keep one function `slot_element_is(ty, pred)` or inline both into `covers`, where the two cases are read together.
- **Kind:** DUPLICATE (minor), WORDING. **Size:** FIXUP.
- **Checked:** 85%. Opened: slot_shapes.rs 98-115 by read.

### 22. `elements/slot_departures/mod.rs`: `slot_departures` re-derives `results` and `facts` each time it runs and rebuilds `PositionFacts` per body

- **Where:** `slot_departures/mod.rs` `slot_departures`: `ResultFacts::proving(...)`, `results.proofs(...)` and the `PositionFacts` literal are built once; `SoleUseTemps::of(function, ...)` is recomputed per body inside the loop, and `ValuePositions::of(function, facts, &temps)` per body.
- **What is rotten:** This is the per-body hot path. The `SoleUseTemps` of one body is an input the program-level pass could share with the other element proofs that also build it for each body (`elem_ownership`, `field_plan` both call `SoleUseTemps::of` for each function). The same temp table is computed three times per compile.
- **Why it will hurt:** Compile time, paid on every compile for every body; the project's rule is to hoist repeated derivations first.
- **Do this instead:** Compute the per-body temp tables once in `program/` and lend them to every consumer.
- **Kind:** UNREADABLE (cost), DUPLICATE. **Size:** OWN COMMIT.
- **Checked:** 60%. Opened: slot_departures/mod.rs 78-115 by read. The other two call sites are from findery usage and the `field_plan.rs` read (`SoleUseTemps::of(f, ownership, strings)` at the `FieldEvidence::gathered` loop, which I did read). Cost is structural.

### 23. `elements/unique_array_params.rs` and `elements/param_elements.rs`: the parameter stand-in is built through `LocalMinter` in one and by hand in the other

- **Where:** `param_elements.rs` `sole_owners_with_params`: `LocalMinter::for_function(f)` and `minter.fresh(...)`. The earlier-noted `bound_copy_of` in `bindings/own_param_binding.rs` builds a synthetic `HirLocal` id by hand. Both answer "a local standing for parameter p".
- **What is rotten:** Two different ways to mint the stand-in for a parameter, in two folders.
- **Do this instead:** One `ParamStandIns` minting door on `LocalMinter` used by both.
- **Kind:** DUPLICATE. **Size:** OWN COMMIT.
- **Checked:** 55%. The `own_param_binding.rs` side is from report-1 (read earlier), not reopened here.

### 24. `elements/elem_ownership.rs` `owners` and `elements/element_reclaim.rs` `FieldElementOwners::of`: the policy is a flag in a body

- **Where:** `element_reclaim.rs` `prove`: `read_policy == ReadPolicy::NonEscapingBinding` gates `escapes` inside `prove`; `FieldElementOwners::of` uses `NonEscapingBinding`, `never_read` uses `Strict`.
- **What is rotten:** The read policy is a value passed in and tested inside one function, so the body answers two questions depending on a flag. CONV-015 forbids a positional flag; this is an enum, but it still changes the walk's meaning at one `if`.
- **Do this instead:** Two `prove_*` functions sharing the walk through the `OwnershipScan` type, with the policy as the type's field, not a parameter of `prove`.
- **Kind:** UNREADABLE. **Size:** OWN COMMIT.
- **Checked:** 70%. Opened in the earlier pass (summary: element_reclaim.rs read in full).

### 25. `elements/reclaim_proof.rs` and `elements/elem_disqualifier/stores.rs` disagree on what a store in value position means

- **Where:** `reclaim_proof.rs` `visit_expr` (the value-position `Assign` branch: `HirLValue::Index` rejects `place(receiver)`; `HirLValue::Field` rejects unless `is_fresh_buffer`). `stores.rs` `takes_over` and `lends_the_whole_array` (findery duplicates: 0.81 alike) decide the same appearance for the teardown walk.
- **What is rotten:** Two walks decide the same appearance by two rules, and the reclaim proof's rule is written inline in a `visit_expr` while the teardown's is a named method. A reader comparing them must reconstruct both.
- **Do this instead:** One named method per appearance on the shared place type (finding 1), asked by both walks.
- **Kind:** DUPLICATE, UNREADABLE. **Size:** OWN COMMIT (goes with finding 1).
- **Checked:** 65%. `reclaim_proof.rs` visit_expr read in full; `stores.rs` only in the findery excerpt.

## Coverage: what this pass opened

Opened by read in this pass (production code, `#[cfg(test)]` filter corrected):
- `elements/`: `reclaim_proof.rs` (whole), `reclaim_proof/named_slots.rs` (whole), `unique_array_params.rs` (whole, production), `slot_values.rs` (whole), `slot_departures/mod.rs`, `slot_departures/flow.rs`, `slot_departures/scan.rs` (whole), `slot_shapes.rs` (whole), `taken_element.rs` (whole), `placed_names.rs` (whole), `reclaim_lends.rs` (whole), `fresh_arrays.rs` (whole), `owned_array_producers.rs` (whole), `param_elements.rs` (whole), `array_aliases.rs` (whole production; the `#[cfg(test)] mod tests;` line is in the file).
- `fields/`: `accessor_views.rs` (whole), `field_plan.rs` (whole production).
- `program/`: `callee_returns.rs` 296-342 only.
- `handles/abandoned.rs`: 155-168, 225-238, 298-312 (by read; the rest by findery excerpt).
- `unwind/`: none opened in full; `unwind_withheld.rs` 57-97 and `mod.rs` 1-8 via findery excerpts only.

Opened in the earlier pass (summary, not reopened here): `elements/mod.rs`, `appearance_modes.rs`, `body_values.rs`, `deferred_buffer.rs`, `elem_disqualifier.rs`, `elem_disqualifier/looks.rs`, `parts.rs`, `stores.rs`, `elem_ownership.rs`, `element_reclaim.rs`, `unrowed_kinds.rs` (macro region).

NOT opened in full (named, not read):
- `elements/`: `slot_departures` tests (out of scope), `elem_disqualifier/tests.rs` (tests), and the rest of `unrowed_kinds.rs` (the non-macro lines).
- `fields/`: `disqualifier.rs`, `field_store.rs` (by findery excerpts 127-171, 246-262, 565-579, 924-955 only), `field_release.rs`, `store_rule.rs`, `taken_field.rs`, `written_fields.rs`, `whole_values.rs`, `snapshot.rs`, `decline.rs`, `local_views.rs`, `literal_views.rs`, `literal_field_tests.rs` and the other `*_tests.rs` files (tests, not read).
- `program/`: all except `callee_returns.rs` 296-342 and the `ProgramFacts::of` header by findery: `program_facts.rs` (rest), `returns_fresh.rs`, the others.
- `unwind/`: all, except findery excerpts.
- `handles/`: the rest of `abandoned.rs`, and the others in the folder.
- `reclaim/` (19 files, about 3600 production lines): NOT read in this pass.
- `ledger/` (12 files, about 1900 lines): NOT read in this pass.
- `walk/` (27 files, about 5800 lines): NOT read in this pass beyond the earlier partial reads in report-1.
- `bindings/` (48 files, about 9300 lines): NOT read in this pass beyond the earlier partial reads in report-1.

Findery queries run in this pass (per folder):
- `elements/**`: `duplicates` (paths elements/**), `divergence`, `doc-sync`, `usage` (UniqueArrayParams, stamp_caller_elements), `similar` (OwnedArrayProducers). Five queries.
- `fields/**`, `program/*`, `unwind/**`, `handles/**`: `duplicates` (one call covering all four), then `doc-sync` (fields), `divergence` (unwind), `usage` (program), `similar` (handles). Five queries; the findery per-folder minimum of four (similar, divergence, doc-sync, usage) is met for `elements/`, not for `fields/`, `program/`, `unwind/`, `handles/` (each got one intent only).
- `reclaim/`, `ledger/`, `walk/`, `bindings/`: no new queries in this pass; report-1 holds the earlier ones (about 15 plus duplicates).

Base-fault section (present at 068a26272b, one line each, not counted as branch findings):
- `handles/abandoned.rs` `visit_value_block` (157-166) and `visit_block` (227-236) repeat the same statement loop, differing only in the tail: base has it (`grep -c` = 3).
- `elements/owned_array_producers.rs` `with_proven` test helper placed between the type and its impl (base has it, count 1).
- `elements/slot_shapes.rs` `has_refcount_slot` / `holds_owned_buffers` pair (base has both, count 2).
- `fields/field_plan.rs` `free_bare_where_elements_moved` (base has it, count 2): the doc says "Every other field abandons its elements" and the code path is the same.
- Report-1 finding 3 (count_spine vs opaque_depth): withdrawn above; base, branch, and unreachable.

Report-1 findings: unchanged except finding 3 (withdrawn). Findings 1 to 2 and 4 to 19 of report-1 were not re-checked in this pass.

## Five worst new findings

1. Finding 5: `slot_departures/scan.rs` order-dependent `settled` side channel (BUG-risk, OWN COMMIT).
2. Finding 10: `reclaim_lends.rs` `ptr::eq` decides the no-alias lend by address identity (BUG-risk, 70%).
3. Finding 15: `looks.rs` guard fallthrough hidden in `expr_kinds_without_row!`, fail-open for a new variant (BUG-risk, 65%).
4. Finding 1: the reclaim proof and the teardown proof each answer the candidate-place question with their own copies (DUPLICATE, OWN COMMIT).
5. Finding 2: `FieldPlanInputs::element_proof` re-packs six fields into `ElementProofInputs` by hand (DUPLICATE, LAYER, OWN COMMIT).
