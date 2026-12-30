# rev12 report-1: drop_insertion walk, ledger, unwind, decision, program

Slice: `R/rev12/part-1.diff` (8474 lines), scope `drop_insertion/{walk,ledger,unwind,decision,program}`.
Read-only. No cargo, no git state change, no repository edit.
Findery: 61 `search` calls (listed at the end). `duplicates` was NOT run on the folders.

Verdicts used: rev8 to rev11 FALSE and settled items were not re-reported. Where a candidate overlaps a known item, that is stated.

---

### 1. The `awaits_its_first_value` rule changed its key and nobody wrote down why, and a value-less `T[]` may now lose its early release
**Where**: `walk/decl.rs:79-88` (new `awaits_its_first_value`); base `walk/decl.rs:75` (`decl.init.is_none() && decl.ty.is_dynamic_array()`).
**What is rotten**: the base rule asked "is this a value-less dynamic array". The new rule asks "is this in `NullStarts`, or is the type strong-refcounted". A value-less `T[]` that no sole-owner store fills is not in `NullStarts` (`bindings/null_start.rs` only keeps names some store makes sole owner), so it no longer counts as awaiting its first value. That is a changed release decision for a case the base rule covered, and the diff shows no test or doc line for it.
**Why it will hurt**: a value-less array that is released on a path before any store is read as if it had been filled. Doctrine says in doubt keep a leak, not a double free; this flips the doubt the other way without a line saying so.
**Do this instead**: either prove the new key covers every case the base rule covered (a test: value-less `T[]` whose only store lends, released on an early exit), or restore `is_dynamic_array()` in the disjunction. Write the reason in the item doc.
**Kind**: BUG (behaviour change, unproven)
**Size**: OWN COMMIT (the commit that introduced `NullStarts` in the decl walk)
**Checked**: 45% (base line confirmed by `git show 068a26272b:.../walk/decl.rs`; the early-exit consequence not run)

### 2. `values_enclosing` filters the first level and not the levels it walks into
**Where**: `program/callee_returns.rs:283-294`.
**What is rotten**: `inside.retain(!names_no_storage && !is_counted_handle)` runs once on the first set. Inside the `while` loop, `inside.extend(named.filter(!ptr::eq))` and `enclosing.extend(named)` add the second and deeper levels with no storage or counted-handle filter. The same question ("which values does this release take with it") is answered with two different filters depending on depth.
**Why it will hurt**: `locals_releasing` feeds `values_enclosing` directly; a no-storage or counted-handle local at depth two is reported as taken by a release, and the release-suppression decision reads that. The direction of the error is not stated anywhere in the doc.
**Do this instead**: apply one predicate to every value the loop admits (filter when a value enters `enclosing`, not only at the seed), and say which way "conservative" runs in the doc comment.
**Kind**: BUG (probable)
**Size**: FIXUP into the commit that added `values_enclosing`
**Checked**: 60% (code read; direction of the over-approximation not run)

### 3. The test oracle for nested-store classification is not the production classifier
**Where**: `walk/nested_store.rs:239-246` (`stores_an_object`: `matches!(store.value.ty, HirType::HeapOwned(_))`), against production `nested_store.rs:74` (`self.types.admits(&store.value.ty)`).
**What is rotten**: the test decides "this store owns an object" with its own `HeapOwned` match, then asserts `names_given_in(body) == ["HeapOwned"]` (lines 373, 399). The test certifies its own model, not the `ReclaimableTypes::admits` that production uses. Shared, weak, array and trait values are not exercised through the same door.
**Why it will hurt**: a change to `admits` leaves this file green. That is the exact "green on broken code" pattern doctrine names.
**Do this instead**: call `ReclaimableTypes::admits` in the test oracle, or drive the test through the production path and assert on the rewritten output.
**Kind**: DUPLICATE (classifier twice), BUG-test
**Size**: FIXUP into the commit that added `nested_store.rs`
**Checked**: 85%

### 4. `fresh_locals` now judges `a = b;` like `let a = b;`, which flips a verdict without a proof in the diff
**Where**: `program/fresh_locals.rs:106-120` (`store_storage`), replacing the old refusal of names.
**What is rotten**: a store of a name used to be refused; it is now judged by the initialiser rule. The doc says both names are judged alike. A store can also read a value that was lent earlier; a `let` cannot. The diff does not show that the initialiser rule is sound for an overwrite that leaves the old value's owner alive.
**Why it will hurt**: a store-judged-fresh local lets the caller release storage another name still holds, which is the double-free side of the doctrine.
**Do this instead**: add the proof as a test (store of a name that is still owned elsewhere, released once), or keep the refusal and add a separate path for the `let` form.
**Kind**: BUG (verdict change, unproven)
**Size**: OWN COMMIT (it changes which programs get a release)
**Checked**: 35%

### 5. A test rename silently flips a verdict
**Where**: `program/returns_fresh.rs` tests: `..._rewritten_from_another_local_is_unproven` renamed to `..._another_fresh_local_is_fresh`.
**What is rotten**: the name and expectation of a test changed from "unproven" to "fresh" in a rename-shaped hunk. The summary-level doc says "two names for one block". Whether a move into a second local keeps the proof is a soundness claim, and it is carried by a rename.
**Why it will hurt**: the next reader sees a green test named "fresh" and trusts it; nobody will ask whether the move was ever checked.
**Do this instead**: split the rename from the verdict change. The verdict change gets its own commit and its own justification in the body; the rename alone goes in a fixup.
**Kind**: BUG (verdict change hidden in a rename)
**Size**: OWN COMMIT
**Checked**: 40%

### 6. `Walker` literal in `for_function` holds the same fact twice
**Where**: `walk/for_function.rs:143-144`: `rebound_locals: leaving.index_only.rebound().clone(),` and `index_only: leaving.index_only,`.
**What is rotten**: one body fact (the re-bound set) is copied into a second field in the same literal. Two fields for one fact is the drift CONV-040 forbids; the copy can go stale the day one of them is written.
**Why it will hurt**: the `Walker` is already a god state; a second owner of the same set is how the two halves diverge without a diagnostic.
**Do this instead**: read `rebound` through `index_only` alone (`self.index_only.rebound()`), delete `rebound_locals`.
**Kind**: DUPLICATE
**Size**: FIXUP into the commit that added `rebound_locals`
**Checked**: 90%

### 7. The `Walker` is still a god state, and this diff grows it
**Where**: `walk/walker.rs` (new fields `null_starts`, `still_owned`, `placed_in_slots`, `slots_left`, `read_past_stores`; side channels `pending_binders`, `store_epilogue`, `foreign_choice`), and `walk/for_function.rs:115-180` (one literal of about seventy fields).
**What is rotten**: the diff adds five fields and removes one (`awaiting_store_release`), and every new analysis answer is parked in the walker so a body can read it back later. The literal in `for_function` builds every fact of the pass in one body. The file doc on `walker.rs` does not list the fields by owner.
**Why it will hurt**: nobody can say which phase writes `slots_left` or `read_past_stores` without grepping; the walk's mutation window (the `//!` of `mod.rs`) is violated by any new field.
**Do this instead**: group the body facts into one value built by `BodyFacts::of`, read by the walk; keep the mutable walk state (`exits`, `releases`, `decisions`) alone on `Walker`. Each side channel gets an owner and a window in its doc.
**Kind**: LAYER (responsibility in the wrong carrier)
**Size**: OWN COMMIT (a refactor commit, not a fixup)
**Checked**: 95%

### 8. `re_evaluable` is a free HIR shape predicate in sema; it belongs beside `is_pure_arith_leaf` in axle_hir
**Where**: `walk/element_store.rs:277` (`fn re_evaluable(expr: &HirExpr) -> bool`), used by `StoredSlot::is_readable_twice`. The sibling is `crates/0-base/axle_hir/src/expr/predicates.rs:218` (`is_pure_arith_leaf`), a method on `HirExpr`.
**What is rotten**: a pure HIR shape question ("is this a literal, a local, a parameter or a field chain over one") is written as a free function in sema, next to a near-identical predicate that already lives in the HIR. The house rule for HIR classifiers says they are methods in `axle_hir`.
**Why it will hurt**: two predicates for "re-reading has no effect" will drift; the element index path will admit a shape the arithmetic path refuses, or the reverse.
**Do this instead**: move it to `HirExpr::is_re_readable(&self)` in `axle_hir/src/expr/predicates.rs`, beside `is_pure_arith_leaf`, and make `is_pure_arith_leaf` reuse it or the other way round.
**Kind**: LAYER
**Size**: OWN COMMIT (touches axle_hir)
**Checked**: 90%

### 9. `unwind/still_owned.rs` is a layer spill: an `impl Walker` lives in `unwind/`
**Where**: `unwind/still_owned.rs` (`fn note_still_owned` at line ~271, `impl Walker<'_>`), and `unwind/mod.rs` declares it as an unwind module.
**What is rotten**: the unwind folder is meant to hold the question "which releases a raise still owes". This file also holds the walker method that writes the still-owned state back into the walk, and the `put_back_at` that edits the entry list. Answering and writing sit in one file, with the walker on top.
**Why it will hurt**: `unwind/` can no longer be read without the walker; the placement grammar of CONV-018 is broken for this folder.
**Do this instead**: keep `StillOwned`, `TakingScan`, `RaisingSites` in `unwind/`; move `note_still_owned` and the `Walker` methods to `walk/` (where `walker_ops.rs` lives).
**Kind**: LAYER
**Size**: OWN COMMIT
**Checked**: 80%

### 10. `release_of_unplanned_array` runs two classifiers for one question
**Where**: `walk/emit_dec.rs:234-258`. `taken_from_an_enum` picks `tables.slots().cleanup_of(element, ElementOwnership::owns_objects())`; the other arm calls `elements_released_with(element, name.shaped_by)`, which is also the arm that records `slots_left` (`bindings/classify.rs:149-161`).
**What is rotten**: "what is released from each element of this array" is answered by two doors, and only one of them records the `slots_left` refusal. The name `taken_from_an_enum` is a check on `binder_owns_payload`, so the name is wrong for what it tests.
**Why it will hurt**: the enum-binder path never reports a refused slot, so a `SlotMayHaveAnotherOwner` line can be missing for exactly the binders that need one.
**Do this instead**: one door (`elements_released_with`) with the enum-binder case passed as a named input (`ElementOwnership::of_binder_payload`), and rename the binding to what it tests (`binder_owns_its_payload`).
**Kind**: DUPLICATE, WORDING
**Size**: FIXUP into the commit that added `release_of_unplanned_array`
**Checked**: 80%

### 11. `BoundStorage::InlineElements` is returned for every inline array; the sole-owner check happens later and sets a side channel
**Where**: `walk/bound_storage.rs` (the `InlineElements` variant, returned from `storage_bound_by`); `walk/inline_elements.rs:47` (`file_inline_elements` checks `sole_object_owners` and writes `slots_left`).
**What is rotten**: a classifier named "what a `let` holds" answers `InlineElements` for any inline array and leaves the real question (is each element sole-owned) to a later function that also writes a side channel. The name of the variant says what is held, the answer says what might be released.
**Why it will hurt**: a reader of `storage_bound_by` learns nothing about refusals; the refusal lives in a different file and a different carrier.
**Do this instead**: `storage_bound_by` returns the proven answer (`InlineElements` only when the sole-owner set already holds the name), or the variant is renamed `InlineArrayToCheck`.
**Kind**: UNREADABLE, LAYER
**Size**: OWN COMMIT
**Checked**: 55% (variant read from findery snippet; body of `storage_bound_by` not fully read)

### 12. `DiscardedValue` and `DiscardedValueMut` are one classification written twice
**Where**: `walk/discarded_value.rs:22-62`. `DiscardedValue::of` and `DiscardedValueMut::of` match the same variants (`Block`, `Match`, `MatchType`, ...). The test (per the diff) clones every expression (`&mut expr.clone()`) to compare the two.
**What is rotten**: the same answer ("what kind of block-holding value is dropped here") is written once for reading and once for rewriting, and the test papers over the second copy with clones.
**Why it will hurt**: a variant added to one enum and not the other compiles, and the rewriter skips the new shape.
**Do this instead**: one enum generic over borrow kind, or `DiscardedValueMut` produced from the same match through a macro-free helper that returns the variant index.
**Kind**: DUPLICATE
**Size**: OWN COMMIT
**Checked**: 90%

### 13. `ExprPosition` and `StoreSite` are the same position flag, defined twice
**Where**: `unwind/still_owned.rs:136-143` (`enum ExprPosition { Outermost, Nested }`); `reclaim/store_rebind.rs:42-50` (`enum StoreSite`, which the `StoreScan` in `program/collectors.rs:149-155` carries).
**What is rotten**: two enums record "is this expression the statement itself or nested in it", one in unwind and one in the store scan. The two walks answer the same question about the same tree.
**Why it will hurt**: a fix to one position rule (the `try` floor, for example) will not reach the other.
**Do this instead**: one `StatementPosition` enum in `ledger/` or `axle_sema_facts`, used by both walks.
**Kind**: DUPLICATE
**Size**: OWN COMMIT
**Checked**: 85%

### 14. Every `Walker` nested-value rewrite uses the `mem::replace` placeholder idiom, and one of them clones the whole expression to dodge the borrow checker
**Where**: `walk/nested_store.rs` `visit_expr` (`let mut store = expr.clone();`), `wrap_store` (`HirExpr::error` placeholder with `mem::replace`); `walk/nested_blocks.rs:114-124` (`make_body_a_block`, the same placeholder idiom).
**What is rotten**: G-1 says a clone is a design smell unless the value must outlive its source. Here the clone exists only so the walk can borrow the store and the expression at once, and the placeholder is repeated in two files.
**Why it will hurt**: a deep clone of a nested store runs on every store walked; the placeholder can escape if a path forgets to put the value back.
**Do this instead**: take the expression out with one helper (`HirExpr::take_for_rewrite`) used by both files, and rebuild the store from the owned value rather than cloning.
**Kind**: DUPLICATE, UNREADABLE (G-1)
**Size**: FIXUP into the commit that added `nested_store.rs`
**Checked**: 75%

### 15. `RaisingSites::under` walks a subtree for every taking node
**Where**: `unwind/still_owned.rs:225-229` (`fn under(node)` builds a new `RaisingSites` and walks the operands), called from the per-node path in `TakingScan`.
**What is rotten**: for a deep chain of operators the subtree is walked once per taking node, so the cost is quadratic in the depth of the expression; the scan does not reuse the result of the parent.
**Why it will hurt**: a long arithmetic or string-concatenation chain in user code compiles slowly, and the cost does not show in any test.
**Do this instead**: compute the raising sites of the whole expression once, bottom up, and look them up by node id.
**Kind**: UNREADABLE (perf), LAYER (the scan answers a question the parent already answered)
**Size**: OWN COMMIT
**Checked**: 60% (complexity read from the code; no timing run, which is correct for a review)

### 16. `DecidedBy` is documented as "what decided", but the variants control order among defer bodies
**Where**: `ledger/scope.rs:113-122`: doc "What decided that a name owes a release, which says where it runs among the deferred bodies of its block."; the variants are `Declaration` and `Store`, and `walk/stmt.rs:140-141` chooses `register_in` or `register_in_behind` by it.
**What is rotten**: the name says who decided, the doc and the code say where it sits in the exit order. A reader who trusts the name will think a store "decided" something it did not.
**Why it will hurt**: the next person adding a third decider will put it in the wrong order class because the name promised a different axis.
**Do this instead**: rename to `ExitOrder` (`Declared`, `StoredLater`) and make the doc say "which exit slot the release takes".
**Kind**: WORDING
**Size**: FIXUP into the commit that added `DecidedBy`
**Checked**: 80%

### 17. `evaluate_ahead` declares a temp and returns the declaration; its name says it evaluates
**Where**: `walk/element_store.rs:187-205`. Doc: "Declare a temp holding `value`, and leave a read of it in its place." Return type `HirStmt`.
**What is rotten**: a function named for evaluation returns a `let`. Callers must read the body to learn that they receive a declaration to place before the store.
**Why it will hurt**: the caller order (declaration before store) is the invariant, and the name hides it.
**Do this instead**: `declare_temp_for(value) -> HirStmt`, and state in the doc that the caller places it before the store.
**Kind**: WORDING
**Size**: FIXUP
**Checked**: 85%

### 18. Two `settle_tail_store*` names one letter apart, and a doc block stacked above the wrong function
**Where**: `walk/rewrite.rs:61` (`settle_tail_store`, doc "Do for a tail what the statement walk does..."), `rewrite.rs:95-97` (`settle_tail_stores`, no doc), and `rewrite.rs:18-32`: two doc blocks ("Lift a store parked in `block`'s tail..." and "Open the frame of a block...") stacked above `open_block_frame` (line 22).
**What is rotten**: singular and plural name different operations; the plural one has no doc; the first doc block belongs to `settle_tail_store` and sits in front of `open_block_frame`.
**Why it will hurt**: a reader fixing one will change the other; the doc of the tail operation is read against the frame opener.
**Do this instead**: rename the plural to `settle_block_tail_stores` and document it; move the "Lift a store" paragraph onto `settle_tail_store`.
**Kind**: WORDING, DOC
**Size**: FIXUP (into the commit that introduced `rewrite.rs`'s tail handling)
**Checked**: 95%

### 19. `body_facts.rs` says "Four questions" and defines five structs
**Where**: `walk/body_facts.rs:3` ("Four questions, each asked of the untouched body..."); structs at lines 68 (`ElementOwners`), 130 (`LeavingNames`), 165 (`StoreReleases`), 210 (`ExitReleases`), 282 (`SharedNames`).
**What is rotten**: the module doc counts four and the file holds five. The chain diagram in the doc does not show the fifth.
**Why it will hurt**: a reader who believes the doc will think `SharedNames` is part of another question, or will miss it entirely.
**Do this instead**: fix the count and add `SharedNames` to the chain.
**Kind**: DOC
**Size**: FIXUP into the commit that added `body_facts.rs`
**Checked**: 95%

### 20. `body_facts` recomputes the same tables in several structs
**Where**: `walk/body_facts.rs` (`tables.callee_returns()` in `ElementOwners::of` at line ~80; `departure_doors(Some(&placed_in_slots))` in `LeavingNames` and `ExitReleases`).
**What is rotten**: the same derived table is rebuilt per struct instead of once in the body facts; the doc says each question is answered once.
**Why it will hurt**: each rebuild is a second owner of the "which doors does this body have" fact; the two can diverge if `placed_in_slots` changes between them.
**Do this instead**: build the doors once in `BodyFacts::of` and pass the value to each question.
**Kind**: DUPLICATE
**Size**: OWN COMMIT (goes with finding 7)
**Checked**: 60%

### 21. `still_owned.rs` duplicates the unwind-edge predicate
**Where**: `unwind/still_owned.rs` (`carries_unwind_edge && names_one_node` in `note_spine` and in `RaisingSites::visit_expr`, line ~217-233).
**What is rotten**: the same two-part test is written in two places; the second copy is what decides a raising site.
**Why it will hurt**: a change to one half of the test is not seen by the other.
**Do this instead**: one method `HirExpr::is_unwind_site_naming_one_node` (or a `RaisingSites::admits(expr)` used by both).
**Kind**: DUPLICATE
**Size**: FIXUP
**Checked**: 50%

### 22. Return shapes of the release helpers are inconsistent
**Where**: `walk/emit_dec.rs`: `release_of_unplanned_array -> HirStmtKind` (line 238), `release_of_registered_type -> Option<HirStmtKind>`, `give_count_back -> HirExpr`, the `release_by_plan` family returns `HirStmt`.
**What is rotten**: four helpers that all produce the release of one value return four different shapes; the caller has to know which shape each returns to wrap it.
**Why it will hurt**: adding a release kind means picking a shape by reading the neighbour, and the wrong pick is a type error only where the wrap is missing.
**Do this instead**: all release helpers return `HirStmtKind` (or all `HirStmt`), and the statement wrap happens once at `file_release`.
**Kind**: UNREADABLE
**Size**: OWN COMMIT
**Checked**: 80%

### 23. `settle_tail` and the release-order docs describe three orderings in one place
**Where**: `walk/block_tail.rs:38-61` (`finalize_block_tail`), with the `left_in_place` arm at lines 56-59 (`releases_then_value(left_in_place...)`, then `left_in_place`), and the `tail_must_run_first` table in the doc.
**What is rotten**: `left_in_place` reads as a value that was moved and put back; the code does not move it, it passes the existing result through. The name is borrowed from the flag vocabulary (`flag_in_place.rs`), where it means something else.
**Why it will hurt**: a reader who knows `flag_in_place` will expect a flag write here and find none.
**Do this instead**: `unchanged_result` or `tail_as_it_stands`.
**Kind**: WORDING
**Size**: FIXUP
**Checked**: 60%

### 24. `collectors.rs` is named for a store-scan mechanism it does not describe
**Where**: `program/collectors.rs` (holds `StoredNames`, `PossibleNames`, `StoreScan`, `StoreSite`).
**What is rotten**: "collectors" says nothing about stores, names or provenance; the previous name `collect_locals` was removed, and the module kept the old word.
**Why it will hurt**: a new reader will look for stores under "collectors" and not find the store-scan question.
**Do this instead**: rename to `program/stores_into_names.rs`, or `program/store_scan.rs`.
**Kind**: WORDING
**Size**: OWN COMMIT (a rename of a file, so its own commit)
**Checked**: 70%

---

## Cleared (checked, not findings)

- `flag_moves_before` removed from the `superseding_shared_store` and `superseded_shared_field` paths of `rewrite_stmt`: the store is still walked by `release_superseded_shared` / `release_superseded_shared_field`, which call `handle_stmt(store)`, and `handle_stmt` marks the spine at `walk/stmt.rs:302`. No lost move.
- `WrittenIntoParameter`: no match anywhere in `crates/` (`git grep`). The variant is gone; the `sites.rs` doc cut I noted is a wording nit, not a dead variant.
- `awaiting_store_release`, `claim_store_release`, `file_abandoned_handle_release`: no matches in the working tree.
- `leak_blocker` new variants (`LentToAnUnjoinedTask`, `PartHeldElsewhere`): present in `decision/journal.rs`; the catalogue in `axle_sema_decisions/src/blocker/all.rs` was not fully read, so this is not cleared beyond the mapping.

## Not verified or not read

- `program/program_facts.rs` tail after the `FieldWriters::of` hunk.
- `ledger/release/lookup.rs` and `ledger/withheld.rs`: read as hunks only.
- `walk/carried_fields_tests.rs` top: partly read.
- `bindings/bound_storage` body of `storage_bound_by`: read as findery snippet only (finding 11 is 55% for this reason).
- `decision/facts.rs`, `decision/journal.rs`, `decision/table.rs`: hunks only.
- `duplicates` tool not run on any folder.

## Findery queries (61 `search` calls)

1. Walker god state fields drop insertion (review)
2. handle_stmt dispatcher statement walk (usage)
3. raising site still owned withdrawn release unwind edge (similar)
4. RaisingSites under operands unwind carries edge (symbol)
5. spine nodes of an expression that run before a door (code)
6. DiscardedValue discarded value blocks statement position (similar)
7. StoreScan StoredNames store into local another local names (symbol)
8. BoundStorage what a let holds storage kind (symbol)
9. null start value-less declaration first store releases (code)
10. awaiting_store_release claim_store_release value-less buffer (usage)
11. DecidedBy register_in_behind deferred body exit order (usage)
12. ExprPosition Outermost Nested mem replace position flag (similar)
13. StoreSite Statement Nested enum store position (symbol)
14. settle tail store block tail release (symbol)
15. rebound locals index only walker field (usage)
16. values enclosing block names no storage counted handle filter (symbol)
17. release of an unplanned array element cleanup classifier (symbol)
18. is_readable_twice re_evaluable pure expression read twice (symbol)
19. is_pure_arith_leaf expression predicates HIR (usage)
20. reach blocks of expression nested value blocks search (similar)
21. evaluate ahead declares temporary for store value (symbol)
22. InlineElements sole owner inline array elements release (usage)
23. finalize block tail left in place value taken put back (symbol)
24. Premises trait of_local of_field owns nothing storage provenance (implementations)
25. StorageProvenance match exit value owed if abandoned (usage)
26. rewrite stmt superseding shared store flag moves before (code)
27. WrittenIntoParameter in place decision variant (symbol)
28. ReclaimableTypes admits null types reclaim decision (usage)
29. release_is_a_count is_counted_handle counted handle classification (usage)
30. DiscardedShape block tail shape arm position (similar)
31. tail must run first releases before value ordering question (symbol)
32. slot cleanup of frame slots element ownership of every slot (usage)
33. sole object owners of a field store slots counted (symbol)
34. Blocker LentToAnUnjoinedTask PartHeldElsewhere leak reason catalogue (symbol)
35. fresh locals store storage a equals b judged like let (symbol)
36. returns fresh sole owner fids local another fresh local (symbol)
37. drop_insertion walker fields one owner per fact duplicate state (review)
38. rebound locals never re-bound index only locals walker (divergence)
39. drop insertion names that lie misleading name decided by (review)
40. drop_insertion module doc four questions body facts (doc-sync)
41. memory mod drop insertion module doc describes walk ledger unwind (doc-sync)
42. nested store wrap store placeholder mem replace clone expression (code)
43. make body a block build error placeholder swap (code)
44. discarded value mutable and immutable duplicate classification expression (duplicates)
45. Walker literal for function constructs all fields state (refactor)
46. exit chain entries side channel pending binders store epilogue foreign choice (review)
47. proof of storage ownership belongs in ownership facts not drop insertion walk (onboard)
48. HIR shape predicate method on expression in axle_hir should live there (usage)
49. is_freed_whole is_a_value_owned_whole value owned whole predicate (symbol)
50. ElementOwners reached by one name grouped set (symbol)
51. departure doors placed in slots recomputed per struct (usage)
52. awaits its first value declaration null init counted handle (code)
53. slot owns what it holds ignores array proof strong refcounted slot (symbol)
54. Walker take then put back left in place finalize tail after value store epilogue lost (code)
55. collectors store scan module holds names stored into a local (onboard)
56. abandoned futures task handle register cleanup replaces handle release (usage)
57. payload storage enum ctor payload dependent path verdict test (test)
58. values named by a local read out of a field of a struct value (implementations)
59. sole_object_owners frame slots slots_left inline elements copy arrays (error)
60. drop insertion walk emit release helper returns HirStmt or HirStmtKind (similar)
61. ReturnSources premises path ctx back pointer carried out set (review)
