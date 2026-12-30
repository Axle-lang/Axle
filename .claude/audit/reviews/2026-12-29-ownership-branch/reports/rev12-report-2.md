# rev12 report 2: drop_insertion/{bindings, fields, elements, reclaim} and the root files

Read-only review. Nothing in the repository was changed. Tip read: fix/perf-and-leaks, working tree.
Furious mode on. Every accusation below rests on lines opened today or on a findery hit I then opened.

### 1. The candidate scan answers "does this init free by its name" with a wildcard on a HIR enum, and it asks a second time in a second ladder
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/bindings/departing.rs:153-157, and the first ladder in bindings/release_by_name.rs:60-104 (`CalleeReturns::release_by_name`)
- What is rotten: `CandidateScan::visit_let` now does `match init.peel_casts().storage_origin()` with `Object(alloc)`, `ZeroedBuffer => false`, then `_ if self.transferred.contains(&local) => true`, then `_ => inputs.results.is_freed_by_its_name(init) && inputs.moved_out.contains(&local)`. The `_` swallows FrameObject, SharedObject, ShareOfOwned, Environment, Branch, Call, StructLiteral, EnumLiteral and every variant added later. `is_freed_by_its_name` (release_by_name.rs:50) is `release_by_name(value) == Serves`, which is a second match on the same `StorageOrigin` with its own `Branch`/`ZeroedBuffer`/`EnumLiteral` arms. The axle_hir page (`.claude/audit/decisions/2026-11-17-ownership-decision-centre.md`, 0.F) says `storage_origin()` is one exhaustive match with no wildcard, so the wildcard here is the one place that goes against the house plan.
- Why it will hurt: the next allocation tier that `storage_origin()` learns to name lands in `_` and is decided by `release_by_name` plus `moved_out` with no proof of its own. Nothing goes red. CONV-003 is broken on a dispatch over an HIR enum, and the two ladders can disagree on the same init.
- Do this instead: write the arms out in departing.rs (`FrameObject | SharedObject | ShareOfOwned | Environment => false`, and so on, no `_`). Better, the answer "this origin's release is freed by its name" belongs to axle_hir (`HirExpr::storage_origin` neighbour, one exhaustive match), and `release_by_name` and the candidate scan both read it. Keep `transferred` as a separate arm before it, with a comment that says why an entry local of an `own` parameter counts as a departure.
- Kind: BUG (risk) / DUPLICATE / CONV-003
- Size: FIXUP for the exhaustive arms; OWN COMMIT for the shared answer in axle_hir.
- Checked: departing.rs:150-158 read; release_by_name.rs:50-104 read; storage_origin.rs:84-119 read via findery; CONV-003 read in .claude/rules/CONVENTIONS.md. Certainty 85%.

### 2. Machines are special-cased at nine sites with two sources of truth, and the candidate scan's exclusion was reversed without the other eight being touched
- Where: bindings/departing.rs (the removed `if f.is_machine() { return Self::default(); }` at the old `DepartingLocals::of`); the others are bindings/flag_candidates/scan.rs:76 (`ReleaseSlot::StaysPut`), bindings/own_param_binding.rs:140, bindings/caller_owned_params.rs:71, fields/taken_field.rs:121, unwind/still_owned.rs:324 (`flag_set_ahead_of`), bindings/split_store.rs:191 (`can_split_the_value_of`), reclaim/turns/mod.rs:168, unwind/unwind_withheld.rs:31-38 (`replayable`, the only one that matches `MachineForm` exhaustively)
- What is rotten: the same question, "is this body a state machine", is asked as `f.is_machine()` (HirFunction, function_methods.rs:194) at five sites and as `self.machine.is_machine()` / `MachineForm` at four. The branch now makes `DepartingLocals::of` read machine bodies "like any other", on the strength of one sentence that points at `machine_lowering::frame::release_nulling`. The same branch keeps `replayable` returning nothing for a machine ("its locals move into the coroutine frame after this pass, and a list naming them would address storage that no longer exists"), and `flag_set_ahead_of` refusing one. So a machine's release can now be withdrawn by a departure on the normal path, while the raise path cannot replay what was withdrawn. The drop_flags.rs module-level sentence "A machine is planned like any other" (drop_flags.rs:159-162) is also not true once `ReleaseSlot::StaysPut` (flag_candidates/scan.rs:76) is taken into account.
- Why it will hurt: a concrete machine body with `let o = new T(); eat(o);` followed by a `raise` in a later statement. The departure withdraws the release on the normal path, the raise path has no replay list (`replayable` is empty for `MachineForm::Unlowered` and `Resume`), and the outcome is a leak at best. If `release_nulling` does not null the handed-on field the way the comment says, it is a double free. I did not prove either way; I could not run anything.
- Do this instead: one answer on the walker, `fn departures_are_modelled(&self) -> bool` on `MachineForm`, asked once per body in `DepartingLocals::of`, `flag_candidates` and `still_owned`. Every other site reads that answer and no site matches `MachineForm` by hand. If the reversal is right, say in one `//!` why (with the `release_nulling` reference). If it is wrong, put the exclusion back.
- Kind: BUG (unproven) / LAYER / DUPLICATE
- Size: OWN COMMIT (the reversal needs its own justification and a sample that is red without it, per CLAUDE.md rule 10).
- Checked: departing.rs:88-96 read; flag_candidates/scan.rs:66-80 read; own_param_binding.rs:132-146 read; still_owned.rs:318-333 read; unwind_withheld.rs:28-40 read; split_store.rs:186-192 read; findery `usage` on `is_machine` (hits: 9 sites). `release_nulling` exists (grep). Certainty 90% on the duplication, 45% on the bug.

### 3. The shared-value split is reached by two branches with opposite gates, and only one of them asks whether a machine may split
- Where: bindings/flagged_stores.rs:85-93 (shared value: `split_shared_value` with no `can_split_the_value_of` check) and bindings/flagged_stores.rs:101-104 (unshared value: `split_shared_value` only behind `can_split_the_value_of`); bindings/split_store.rs:189-192 (`can_split_the_value_of` = `rearm_site(..).is_some() && !self.machine.is_machine()`); bindings/split_store.rs:207 (`leave_shared_value` never checks the machine)
- What is rotten: a shared value of a machine body goes through `split_shared_value`, then `leave_shared_value`, then `rearm`, without ever being asked whether a cancel tears the frame down by its slots. The doc of `can_split_the_value_of` (split_store.rs:186-188) names exactly that hazard as the reason a split is refused. The module doc (split_store.rs:60-64) says "a machine parts a member even when the split could serve it", which describes the parted path and says nothing about the shared path. Two branches that call the same method with two different gates is a special case stacked on a special case with no word about the difference.
- Why it will hurt: a machine with `let b = a; a = V;` where `b` keeps the old value. This is the shape the module doc calls a split. If `rearm_site` finds the declaring block, the snapshot takes the old value's release and the frame slot of `a` is the thing a cancel frees. I did not prove this path reaches a machine with a shared value; the candidate scan's `ReleaseSlot::StaysPut` may keep such a local out of the shared set. If it does not, it is a double free.
- Do this instead: decide the gate once, in `split_shared_value` itself (`if !self.can_split_the_value_of(target) { leave it withheld; journal; return; }`), so both call sites ask the same question. Or, if the shared path is unreachable for machines, say so in the doc of `can_split_the_value_of` and assert it.
- Kind: BUG (unproven) / DOC
- Size: OWN COMMIT
- Checked: flagged_stores.rs:74-112 read; split_store.rs:186-232 read; findery `usage` for `can_split_the_value_of` and `leave_shared_value`. Certainty 35%.

### 4. DropFlags flattens OwnerSet into four structures and asks three different membership questions over them
- Where: bindings/drop_flags.rs:195-212 (`candidates`, `aliases`, `joins`, `PartedMembers::of(&sets)`) against bindings/owner_set.rs:14-27 (`OwnerSet { owner, aliases, joined, adopted_by, parted }`); the membership questions at drop_flags.rs:254 (`is_candidate`), :264 (`is_alias`), :275 (`is_member` = candidates || aliases), :368-377 (`store_targets_flag_candidate` = is_candidate || parted.contains); and `DoorMarks::planned` (door_marks.rs:71-86) which rebuilds `members` from `OwnerSet::members` a fifth time
- What is rotten: `OwnerSet` is the one answer to "which names does this owner's value reach, and which of them part". `DropFlags::planned` copies the owner, the aliases, the adoption and the parted list into four flat collections, and each flat collection has its own question: `is_member` treats parted members as non-members, `store_targets_flag_candidate` treats them as members, and `settle_withheld` uses `is_member`. Nobody can say from the code which of the three answers "member" means. CONV-040/41 says a fact has one owner, here the set is one owner, and it is copied four times.
- Why it will hurt: the next author adds a sixth set-role (a loop-carried owner, say) to `OwnerSet`, updates `members()`, and misses `joins` or `parted`. The flags drift from the sets with no diagnostic. The three "member" predicates already disagree.
- Do this instead: keep `Vec<OwnerSet>` (or a `LocalId -> (set index, role)` map built once) inside `DropFlags`, and make `is_candidate`, `is_alias`, `join_source`, `is_member` and the parted question methods of `OwnerSet` lookups keyed by role. Name the three predicates for what they answer: "is the owner of a planned set", "is a name of a planned set that is not the owner", "parts from its set's value".
- Kind: DUPLICATE / WORDING (`is_member` says more than it means)
- Size: OWN COMMIT
- Checked: drop_flags.rs:104-126, 195-304, 368-377 read; owner_set.rs:11-60 read via findery; door_marks.rs:71-121 read via findery; findery `duplicates` on bindings/ and `usage` on `join_source`/`adopted_by`. Certainty 80%.

### 5. The "release the displaced value" decision is written seven times in reclaim/, and three of its answers are the same two-variant enum under three names
- Where: reclaim/shared_reclaim.rs:69 (`release_superseded_shared`) and :136 (`release_superseded_shared_field`); reclaim/store_generation.rs:194 (`release_accumulator_displaced`) and :273 (`release_over_snapshot`), :159 (`leave_displaced`, the router); reclaim/joined_displaced.rs:46 (`release_displaced_after_tasks`, enum `AfterTasks { Filed, Refused }` at :35); reclaim/alias_handoff.rs:38 (`hand_displaced_to_alias`, enum `AliasHandoff { HandedOn, .. }` at :27); bindings/split_store.rs:165 (`SnapshotHandover { Filed, Refused }`, `#[must_use]`); reclaim/string_reclaim.rs:119 (`handle_accumulator_stmt`)
- What is rotten: findery `duplicates` puts the first three of these in one group at 0.90 alike, and `similar` on "release the displaced value" returns the snapshot/superseded/after-tasks trio together. Each one asks the same question, "who releases the value this store displaces, and was it filed", and each one answers `Filed`/`Refused` (or a near twin) in its own enum. `AfterTasks`, `SnapshotHandover` and `AliasHandoff` are three `#[must_use]` enums for one answer.
- Why it will hurt: a fourth route (the next task-join shape) needs a fourth enum and a fourth copy of "if the ledger has a plan, file it, else refuse", and the refusal semantics drift (one of them says "nothing was handed", another "the store is not provably served"). A caller that matches `AfterTasks::Refused` and forgets `SnapshotHandover::Refused` is silent.
- Do this instead: one `#[must_use] enum DisplacedRelease { Filed(..), Refused(Reason) }` in `ledger/`, one `fn release_displaced(&mut self, target, value, route: ReclaimRoute, span, out) -> DisplacedRelease` in the reclaim router (`leave_displaced`), and the three route functions become private arms that return `DisplacedRelease`. Their differing "where" is a field of `ReclaimRoute`, not a method each.
- Kind: DUPLICATE / LAYER
- Size: OWN COMMIT
- Checked: duplicates output (group [3], 7 copies, 0.90 alike) read; store_generation.rs:113-192 read via findery; joined_displaced.rs:35-79 read via findery; split_store.rs:165-174 read. Certainty 75%.

### 6. `Door::operand_mut` is a getter that rewrites the tree, and its name and doc say it does not
- Where: bindings/departure_doors.rs:105-117 (`Door::operand_mut`), which calls `operand.withdraw_branchless_coalesce()` (crates/0-base/axle_hir/src/expr/values/value_children.rs:210-222, a `&mut self` that sets `nc.branchless = false`) before `choice_operand_reading_mut`; callers bindings/flag_in_place.rs:141 (the walk, rightly mutating) and bindings/own_param_binding.rs:281 (`DoorsTakenOut`, mutating a trial copy)
- What is rotten: the doc says "The read of the name in `node` this door is, for the walk to mark in place". A reader takes `operand_mut` for a lookup. It is a lookup that silently drops the `branchless` stamp of every `??` on the path of the operand, and the stamp is the promise the coalesce is harmless on the present path (value_children.rs:203-208). The one line comment inside the body says "What replaces the read may be an effect" and never says that the stamp is what gets removed.
- Why it will hurt: a planner that calls `operand_mut` to count doors (the planner is meant to read the table without writing) withdraws a stamp that codegen later reads as a fact. CONV-040 says a fact has a named writer; this writes one from a reader's name.
- Do this instead: rename to `operand_to_mark_mut` (or `mark_operand_mut`), and move the `withdraw_branchless_coalesce` call into `flag_in_place` where the marking happens, so the door lookup returns the operand bare. Or split: `Door::operand_reading(&self, node) -> Option<&HirExpr>` for reads, and `Door::operand_to_mark` for the walk.
- Kind: WORDING / LAYER (a stamp withdrawn from a lookup)
- Size: FIXUP for the rename and the doc; the split is OWN COMMIT.
- Checked: departure_doors.rs:91-118 read; value_children.rs:203-222 read via findery and grep; own_param_binding.rs:268-290 read; findery `usage` for `withdraw_branchless_coalesce` and `operand_mut`. Certainty 80% on the hidden write, 60% that it matters in practice.

### 7. `flag_of` falls back to a linear scan over every minted flag on each miss
- Where: bindings/drop_flags.rs:281-293 (`DropFlags::flag_of_value`), called from `Walker::flag_of` (drop_flags.rs:321-324), which has 23 call sites in drop_insertion
- What is rotten: `minted` is keyed by the backing as it was when the flag was minted. A miss on the direct `get` falls back to `self.minted.iter().find(|(key, _)| ledger.resolve(**key) == value)`. Every miss is O(flags minted in the body), each step resolving a key through the ledger. The comment says the fallback exists so "a key filed before a merge still answers". That is a symptom: the map is never re-keyed when two backings merge, so every later query pays for it.
- Why it will hurt: a generated body with a few hundred flagged locals and a few thousand release sites is quadratic in the reads, at compile time, on a path the branch's own notes say is the compile-time budget. Nothing is wrong today, this is cost that grows with the body.
- Do this instead: when the ledger merges two backings, move the flag to the surviving key (the merge is the one place it can happen, and it is in the ledger's own door), so `flag_of_value` is one `get` on `ledger.resolve(value)`. Or key `minted` by the resolved id at query time once per call.
- Kind: BUG (perf, quadratic) / DUPLICATE of the ledger's resolution
- Size: OWN COMMIT
- Checked: drop_flags.rs:279-304 read; 23 call sites counted by grep; findery `code` on `flag_of_value`. Certainty 50% that the body count is large enough to matter; 90% that the scan is linear.

### 8. The spine has four walkers and one free function that lives in the wrong file
- Where: bindings/departure_doors.rs:362-370 (`spine_nodes`, the set), :380-386 (`on_spine`), :390-398 (`covered_on_spine`), which differ only by one `names_one_node()` test; bindings/call_moves.rs:134-140 (`CallMoves::spine_moves`) and :169 (`for_each_spine_node`, the free function the door table depends on)
- What is rotten: `covered_on_spine` re-implements the filter that `spine_nodes` already states (`if node.id.names_one_node()`) instead of sharing it, and its doc points at `spine_nodes` as the definition. The walk over the spine (what "evaluates whenever it runs") is defined in call_moves.rs, which is the module of moved call arguments. `DepartureDoors` imports `call_moves::{self, CallMoves}` only to reach that walk. Findery `duplicates` (group [1] and [7]) puts `on_spine`, `covered_on_spine`, `spine_nodes`, `spine_moves` and `DepartureDoors::at` in the same near-duplicate set.
- Why it will hurt: the day the spine learns a new node kind, it is added to `for_each_spine_node` once (good) but the filter and the set-or-list choice are decided in three other places, and the planner (`on_spine`) and the walk (`covered_on_spine`) can disagree on which door a shared-id node carries. The module doc of departure_doors.rs (line 18-24) says the two readers must agree on every door.
- Do this instead: move `for_each_spine_node` to a `spine.rs` beside `departure_doors.rs` (it is the door table's walk), and give it one visitor that yields `(node, names_one_node)` so the three door readers are three one-line callers.
- Kind: DUPLICATE / LAYER
- Size: FIXUP for the filter sharing; OWN COMMIT for the move
- Checked: departure_doors.rs:355-398 read; call_moves.rs:127-197 read; callers of `spine_nodes` (flag_in_place.rs:60, 112 — NOT dead, confirmed by a second grep) and of `on_spine` (early_exits.rs:57, scan.rs:347) read via grep. Certainty 70%.

### 9. `leaves_past_a_raise` is a receiver-less function that re-implements `subtree_unwinds` inline, and a sibling module imports it from the candidate scan
- Where: bindings/departing.rs:186-202 (`pub(in super::super) fn leaves_past_a_raise(body, local, facts)`); its statement arm at :193 rebuilds `unwind::subtree_unwinds` by hand as `stmt.any_expr(|node| Probe::found_when(unwind::carries_unwind_edge(node)))`; the expression arm at :200 calls `unwind::subtree_unwinds(tail)`; the importer is bindings/own_param_binding.rs:69 and :220
- What is rotten: `unwind::subtree_unwinds` (crates/2-sema/axle_sema_facts/src/cfg/unwind.rs:103-105) is the same predicate at expression level, and no statement-level twin exists, so the statement arm writes the probe in place. The function takes `body`, `local` and `facts` and answers a question about the body and the local: it is a method of the thing that already holds the `BeyondUse` question (CONV-041: "a free function stays only when no value can be its subject"). `own_param_binding` reaches into the candidate scan's file for it.
- Why it will hurt: when `subtree_unwinds` learns to look through a statement's binding of a `let` (a real shape change in unwind.rs), the statement arm is not updated and the two arms of `leaves_past_a_raise` disagree on the same node.
- Do this instead: add `unwind::stmt_unwinds(stmt)` next to `subtree_unwinds` (axle_sema_facts, one line, behaviour-neutral), and move `leaves_past_a_raise` to a method on `BeyondUse` (or `DepartureWatch`), so `own_param_binding` asks `BeyondUse::leaves_past_a_raise` from its own module.
- Kind: LAYER / WORDING / DUPLICATE
- Size: FIXUP for `stmt_unwinds` (no behaviour change); OWN COMMIT for the move.
- Checked: departing.rs:181-202 read; unwind.rs:82-105 read via findery; findery `usage` for `carries_unwind_edge`, `leaves_past_a_raise` callers (own_param_binding.rs:220). Certainty 80%.

## Searches that were not worth a finding (so the next reviewer does not redo them)

- `split_store.rs` `departure_mark_of` twice in one file: already in rev11 #8, not repeated.
- `slot_shapes.rs` `has_refcount_slot` and `holds_owned_buffers`: already in rev10 slot list, not repeated.
- `decision/facts.rs` five `*_site` constructors: already in rev11 #14.
- Machine files over 450 production lines: none. field_plan.rs has 374 production lines before its inline tests, drop_flags.rs 379, departing.rs under the cap.
- `DepartureDoors::spine_nodes` looked dead; a second grep shows two callers in flag_in_place.rs. Dropped.
- `SoleUseParams::owned` exists and is the answer for `own` parameters (rev10 verdict already settled).
- `flagged_stores.rs` `match refused.refusal { NothingConditional => return, refusal => ... }`: a style quibble, not worth a commit.

## Findery queries (61: 5 `duplicates`, 56 `search`)

duplicates:
1. duplicates paths bindings/**
2. duplicates paths fields/**
3. duplicates paths elements/**
4. duplicates paths reclaim/**
5. duplicates paths drop_insertion/*.rs (root)

search:
6. similar: release the displaced value of a store, filed under a snapshot or superseded shared value
7. usage: drop flag set before the statement that moves the value
8. code: is the local read past the store, a part held by an owner or a name
9. usage: StorageOrigin wildcard match release decision
10. similar: machine is_machine special case drop insertion
11. code: own parameter transferred entry local bound to a plan
12. code: flag_of_value linear search over minted backings
13. usage: join_source adopted_by owner set join pairs
14. usage: withdraw_branchless_coalesce mutates the operand while a door reads it
15. docs: replayable withheld entries for a machine coroutine frame
16. docs: split a store into a snapshot and a new flag, the name holds the release
17. similar: proof that an element buffer is reclaimed by the store, same proof for fields and arrays
18. review: which candidate does this expression name, copy of the candidate lookup
19. usage: is_freed_by_its_name release_by_name ReleaseByName Serves
20. review: doc comment says machine is planned like any other but other sites refuse machines
21. usage: ReleaseSlot StaysPut MayMove flag candidate machine
22. code: moved_out walk marks a local that leaves through a door, flag candidate planner
23. code: value_positions PositionFacts ValuePosition classification
24. docs: departure kinds classify how a local leaves a body
25. review: shape predicate on HIR expression belongs in axle_hir predicates
26. code: unique array param caller scan quadratic eligible slots
27. usage: the walk counts doors reached and refuses a body where planned and reached differ
28. usage: for_each_spine_node walk of the statement spine
29. docs: flag_candidates scan decides a binding is a candidate, which departures count
30. code: own parameter binding simulation clones the function per parameter
31. usage: HirFunction locals_in_role TransferredParam entry local
32. review: final_exit fourth reader of the flags, write once table of release statements
33. code: Walker struct fields god state drop insertion pub fields
34. docs: unwind still_owned raising site keeps the release
35. usage: carries_unwind_edge node kinds that can raise
36. code: null start binding declared null, Finder visitor
37. similar: fn that takes an HirExpr and returns a bool, should be a method in axle_hir (drop_insertion paths)
38. doc-sync: drop insertion page says a machine is not planned, while code plans machines
39. divergence: drop-insertion pages describe the reclaim of fields, slots and arrays
40. review: machine form match in drop insertion, which sites refuse a machine
41. code: taken field machine refusal in fields plan
42. review: store_transfer store_rebind exchange reclaim displaced backing
43. similar: DisplacedBacking AliasHandoff AfterTasks enum three answers
44. usage: Disqualifier takes_over lends_the_whole_array stores elements
45. review: moved_out doors table lists no door for the name, refuse a flag
46. usage: DoorReach Marked Unmarked deferred body closure launch door tally
47. usage: synthetic node id, names_one_node, SYNTHETIC node id shared by several nodes
48. review: own array parameter element proof callers handing slots
49. refactor: Walker god state field count, one answer per field
50. usage: leaves_past_a_raise callers own param binding trial body
51. similar: free function taking body local and facts should be a method of the owning type (drop_insertion paths)
52. usage: fact written at a named setter, bare assignment in drop insertion
53. usage: ValuePositions lent_to_tasks departure kind borrowed by a launch
54. code: PositionFacts built per body, SoleUseTemps rebuilt for each function
55. review: table rebuilt for every function in drop insertion driver
56. docs: read_past_store Readers of the named lives relays owned_elsewhere
57. onboard: drop insertion driver orders passes, which table is built once
58. usage: own parameter flag, SoleUseParams owned answer
59. similar: exit_scene and exit paths decide which releases run at a return
60. test: refused reclaim leaves the store unchanged
61. similar: pub field of HirFunction or a fact written by bare assignment in sema passes

## Files of the slice I did NOT read in full

Read in full or in the working range: bindings/departing.rs (diff and 88-202), bindings/flagged_stores.rs (diff and 74-112), bindings/split_store.rs (60-232), bindings/departure_doors.rs (1-130, 355-400), bindings/drop_flags.rs (1-380), bindings/door_marks.rs (diff head and findery), bindings/call_moves.rs (127-197 via findery and grep), fields/field_plan.rs (90-130 and the production count).

Not read beyond findery excerpts and grep: bindings/moved_out.rs (880 lines), bindings/moved_out/walk.rs, bindings/value_positions.rs, bindings/departure_kinds.rs, bindings/read_past_store.rs, bindings/read_past_store_tests.rs, bindings/parked_locals.rs, bindings/flag_candidates/* (scan.rs, scan/serves.rs, scan/exits.rs, scan/walk.rs, parted.rs, joins.rs, early_exits.rs), bindings/flag_in_place.rs (beyond line 141), bindings/flag_minting.rs, bindings/own_param_binding.rs (beyond 132-146, 212-290), bindings/own_params.rs, bindings/own_param_binding.rs, bindings/null_start.rs, bindings/owner_set.rs (beyond the struct), bindings/hand_release.rs, bindings/release_by_name.rs (beyond 50-126), bindings/beyond_use.rs, bindings/caller_owned_params.rs, bindings/taken_field? (not in the slice), bindings/sole_use_temps.rs, bindings/result_names.rs, bindings/door_tally.rs, bindings/departing.rs tests, fields/* (field_store.rs, local_views.rs, field_release.rs, accessor_views.rs, literal_views.rs, disqualifier.rs, store_rule.rs, written_fields.rs, whole_values.rs, decline.rs, taken_field.rs), elements/* (element_reclaim.rs, reclaim_proof.rs, reclaim_proof/named_slots.rs, elem_ownership.rs, elem_disqualifier.rs and its looks/parts/stores, slot_departures/*, placed_names.rs, slot_values.rs, slot_shapes.rs, array_aliases.rs, owned_array_producers.rs, unique_array_params.rs, element_reclaim.rs, body_values.rs, reclaim_lends.rs, appearance_modes.rs), reclaim/* (local_reclaim.rs, local_flow.rs, local_cfg.rs, store_generation.rs, store_rebind.rs, store_transfer.rs, shared_reclaim.rs, string_reclaim.rs, reassign.rs, exchange.rs, alias_handoff.rs, joined_displaced.rs, reclaim_scan.rs, aliasing.rs, flow_escapes.rs, local_reclaim tests, turns/*), and the root files exit_scene.rs, driver.rs, mod.rs, handles/abandoned.rs, handles/relaunched.rs, reclaim/mod.rs.

Verdicts of rev8-rev11 were read and respected. Titles of rev10/rev11 reports skimmed; none of the nine findings above repeats one of them, and the overlaps I checked are listed in the "not worth a finding" section.
