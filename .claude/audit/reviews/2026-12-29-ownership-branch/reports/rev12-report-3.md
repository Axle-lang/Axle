# rev12 report 3: sema passes (outside drop_insertion and hir_analyses), hir_checks, pipeline tables

Read only. Nothing in the repository was changed. Worst first.

### 1. The pipeline's run doc promises a gate that does not exist: blocking checks run on a program the pre-check just refused
- Where: crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs:L103-L108 (doc of `run`), L109-L121 (body). Second place: the `run_pre_check` method at L~142.
- What is rotten: the doc says "the error list is re-tested after the blocking checks and after each later step ... so a step never runs on a program an earlier one has already refused". The body is `run_pre_check(); drop_unjudged_bodies(); run_blocking_checks(); drop_repeated_errors(); if self.has_refusals() { return; }`. `run_pre_check` appends `inputs.faults` into `self.errors` (transforms_schedule `run_schedule`), and nothing tests errors between it and `drop_unjudged_bodies` (a rewrite) and `run_blocking_checks` (every check row, which "runs to its end even after a check has refused"). The doc's claim is false for the pre-check to blocking-check edge.
- Why it will hurt: a pre-check row that refuses a program (a `requires` violation, a fault pushed into `inputs.faults`) still lets the ownership and flow checks walk it. They can add diagnostics on top of a refusal that already said the program is wrong, or hit a shape the refusing row left half-rewritten. The next person who trusts this doc will add a pass "after the gate" and assume the program is clean.
- Do this instead: either add `if self.has_refusals() { return; }` right after `run_pre_check()` (and say so in the doc), or correct the doc to say the gate sits after the blocking checks only. Decide which, then make the doc and the body say the same thing.
- Kind: BUG (behaviour unproven either way) and DOC.
- Size: FIXUP for the doc; OWN COMMIT if the gate is added (it changes which diagnostics a broken program gets).
- Checked: program_run.rs L109-L121 read in full; transforms_schedule/mod.rs `run_pre_check` and `run_schedule` read; checks_schedule.rs L1-L28 "table runs to its end even after a check has refused". Certainty that the doc is false: 95%. Certainty that this changes a diagnostic in practice: 50%.

### 2. The final-exit walk classifies every statement kind twice, and the two classifications disagree on `Return` and `Throw`
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/effects/statements.rs:L35-L72 (`nested`) against L94-L145 (`straight`).
- What is rotten: `nested` puts `HirStmtKind::Return(_)`, `Throw(_)`, `Break`, `Continue`, `Defer`, the loops and `Error` into `Walked::InPart`, and sends `Block` to `nested_block`. `straight` puts `Return(_)` and `Throw(_)` into `walk_hir_stmt` (L113-L114, "takes nothing its operands name") and `Block` into `Walked::InPart`. Both are exhaustive matches over the same enum, so the same variant gets two verdicts in two functions. The only thing that makes them agree in practice is the comment at L131-L132 ("The graph gives each part of these its own node, so none arrives here whole"), which is an invariant held by a comment, not by the type.
- Why it will hurt: the day a `Return` reaches `straight` (a new call path, or the graph stops splitting one construct), its operands are walked as if the statement were a plain expression, and a release inside a returned expression is read as happening on the straight line. That is a silent wrong answer in the journal, and the journal is the only thing this walker produces.
- Do this instead: one classification, `fn kind_of(stmt: &HirStmtKind) -> StmtReading { Straight, Nested, Part }`, exhaustive, that both `nested` and `straight` consult. Then the disagreement cannot be written.
- Kind: UNREADABLE and BUG (latent).
- Size: OWN COMMIT (touches the walk's behaviour surface, with a test for `Return` inside a value block).
- Checked: statements.rs L17-L145 read in full. Certainty the two lists disagree: 100%. Certainty of a wrong answer today: 25%, because the graph splits first.

### 3. `string_array_release` declines to upgrade an array and says nothing: the decision journal has no line for the refusal
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/string_array_release/disqualify.rs:L52-L76 (`disqualified_arrays`), the `Disqualifier` visitor L76-L353; the pass entry is string_array_release/mod.rs.
- What is rotten: `grep -n "record\|decision\|Declined\|journal"` over `string_array_release/` returns nothing. The module doc (mod.rs L1-L40) states that every unproven condition "leaves the cleanup exactly as drop_insertion emitted it, which leaks the payloads". That is a refusal whose consequence is a leak, and it is not filed. The sibling `string_acquire/` has no journal either, and it rewrites argument ownership on refusal paths.
- Why it will hurt: a `string[]` filled with `I64::toString(i)` and abandoned leaks, and the programmer who asks "why is my RSS growing" gets no line saying "disqualified at this store, reason: an element read escapes". The rest of sema (`float_mode`, `promoter`, `drop_insertion`) files its declines, so this pass is the odd one out on exactly the path where the user most needs the answer.
- Do this instead: `disqualified_arrays` returns `HashMap<LocalId, Disqualification>` where `Disqualification` is an enum (`ForeignBuffer`, `StoreNotFresh`, `ArrayHandedOver`, `ElementEscapes`, `StoreUsedAsValue`); the caller files one `Decision` per disqualified array with `Outcome::Declined(Blocker::…)`, the same shape `promoter::note` uses. The `Disqualifier` already knows which of the five rules fired at each `disqualified.insert`.
- Kind: BUG (silent refusal).
- Size: OWN COMMIT (new blocker variants need the decision catalogue updated in the same commit; the page `docs/internal/sema/transforms/` for this pass moves with it).
- Checked: disqualify.rs read at L52-L76 and grepped in full; mod.rs L1-L50 read. Certainty: 92%. Not a duplicate of rev10 2b#18 or 2b#17, which are about where the pass sits and the two engines, not about the journal.

### 4. Three loop walkers, three policies for an unsettled cycle, and one of them blames every resource in the function
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check/flow/loops.rs:L52-L63 (`looping`), L60 (`self.unreleased.extend(self.owed.keys().copied())`); hir_checks/ownership/flow/walk/branches.rs (`walk_loop_fixpoint`, the `Unsettled` arm: pushes `ownership_loop_unsettled` at the loop span and falls back to `unsettled.entry`); hir_checks/ownership/final_exit/solve.rs L83-L124 (`findings` returns `None` on an unsettled solve, which `final_exit/mod.rs` L61-L77 then journals as `BodyNotFollowed`).
- What is rotten: the kernel's `settle_loop_cycle` returns a `#[must_use]` `CycleVerdict`, and each caller decides its own answer to `Unsettled`. Closeable marks every owed resource of the whole function as unreleased, so an innocent resource declared before the loop gets E0511 "not released on every path" because a different resource's loop did not settle. The flow walker reports an internal error at the loop span. final_exit journals "body not followed". Three answers to one question, none of them owned by the kernel door.
- Why it will hurt: a future loop-shaped bug gets fixed in one of the three and not the others, and a user sees a leak message on a variable that was closed on the line above. The conservative direction is right in all three, so nothing goes red; only the message lies.
- Do this instead: the kernel takes the policy. `settle_loop_cycle` (or a sibling `settle_or_refuse`) returns a `CycleRefusal` carrying the header and the loop span, and each walker maps that refusal to its own diagnostic in one place. Closeable keeps only the resources the loop's body declared or reached (`report_held(frame_floor)` already knows which frames), not `owed.keys()`.
- Kind: LAYER (one owner per fact) and BUG (message names innocent resources).
- Size: OWN COMMIT.
- Checked: closeable loops.rs L1-L145 read in full; flow walk branches.rs L60-L155 read; final_exit mod.rs L1-L111 and solve.rs L83-L170 read. Certainty that closeable names innocent resources on an unsettled cycle: 85% (the turn bound makes it hard to reach, so it is latent). Certainty of three policies: 100%.

### 5. A journal-only observer lives under `hir_checks`, the namespace of blocking checks, and the pipeline calls it as a check
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/mod.rs:L1-L20 (its own doc: "It refuses nothing ... journal lines, and the program untouched"), and the call at crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs:L292 (`checks::ownership::final_exit::observe(self.program)`).
- What is rotten: `hir_checks` is documented as the blocking-check folder, and `checks/ownership.md` line 36-43 says "`final_exit/` is not one of the rules of `ownership::check`". The module is a read-only analysis that files decisions. Its own doc says it refuses nothing, yet its placement says it is a check. A reader who looks for "where does a release get proven" lands in the blocking-check folder and finds an observer that never blocks.
- Why it will hurt: the next author adds a diagnostic to `final_exit` because it is "a check", and the observer starts refusing programs under a flag that only the decision recorder enables. The recorder being live would change which programs compile.
- Do this instead: move `final_exit/` to `hir_analyses/memory/final_release/` (analyses are read-only fact producers and files their journal lines there), and call it from `run_analyses`, so the order sits in the analyses schedule with the other observers.
- Kind: LAYER.
- Size: OWN COMMIT (a move plus the doc page path).
- Checked: final_exit mod.rs read in full; program_run.rs L280-L295 read (the `observe_final_releases` step); `hir_checks/mod.rs` not opened, so the claim about its header doc is not made. Certainty: 85%.

### 6. Two `Splicer` visitors, same statement-rebuild skeleton, two insertion shapes, and a shared splicer in `axle_hir` that neither uses
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/ctor_inline/mod.rs:L337-L365; crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/factory_inline/site.rs:L33-L90. The shared mechanism that already exists: crates/0-base/axle_hir/src/build/splice.rs:L171 (`splice_expr`), used by `dispatch/inline_trivial/substitute.rs`.
- What is rotten: both `visit_block` bodies do `mem::take(&mut block.stmts)`, rebuild each statement with the statements a site inserts around it, assign back, and recurse with `walk_hir_block_mut`. The first returns `Option<Vec<HirStmt>>` (body after), the second an `Insertion { before, after }`. Both carry the same comment about "what was just inserted holds no site" in different words. A struct named `Splicer` exists twice, one per module.
- Why it will hurt: the day a third inliner needs the same walk, a third copy follows. A fix to statement order (a `before` that lands after its `let`) must be made twice, and the comments already disagree about which children are eligible.
- Do this instead: one `fn rebuild_statements(block: &mut HirBlock, mut at: impl FnMut(&mut HirStmt) -> Insertion)` in `axle_hir::build` (the descent, the statement vector and the recursion are language facts, no decision inside), and both inliners pass the decision as the closure. `Insertion` becomes one type with `before` and `after`, the ctor form using an empty `before`.
- Kind: DUPLICATE and LAYER (the walk is a language fact, it sits in a pass).
- Size: OWN COMMIT.
- Checked: both `Splicer` impls read; `inline_trivial/mod.rs` import list checked (uses `splice_expr` from `axle_hir::build`). Certainty: 85%.

### 7. The same "declare a fresh mutable temporary" helper is written twice in the machine-lowering waits, with two signatures
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/waits/normalize.rs:L353-L375 (`Hoister::name`, takes `&mut HirExpr` and rewrites the value in place); crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/waits/waiting_choices/mod.rs:L181-L194 (`Choices::name`, takes the value by move and returns a `Slot`).
- What is rotten: both mint `self.minter.fresh(name_of, ty, span)`, build `HirVariableDecl { local, name: name_of(local), ty, init, mutability: Mutable }`, push a `VariableDecl` statement, and return the local. Two helpers, one mechanism, and the caller has to know which shape it is talking to.
- Why it will hurt: `Mutability::Mutable` is a decision (a hoisted wait is a temporary, not a user binding). If one of them is later changed to immutable, the await machine's hoisted names differ from the choice names and the state machine reads a stale slot.
- Do this instead: `LocalMinter::declare_temporary(&mut self, name_of, value: HirExpr, span, out: &mut Vec<HirStmt>) -> LocalId` in `hir_passes/mod.rs` next to the minter, with the `Hoister` variant reading the local back through `build_expr`. One mechanism, one place for the mutability decision.
- Kind: DUPLICATE.
- Size: OWN COMMIT (the minter is shared with three other passes; the move needs the call sites in one commit).
- Checked: both functions read in full. Certainty: 80%.

### 8. Two table-authoring grammars for the same kernel entry: `checks_schedule` rebuilds `Row` under other names
- Where: crates/2-sema/axle_sema_passes/src/pipeline/checks_schedule.rs:L60-L121 (`check`, `transform`, `stamp`, `row`, all building `PipelineEntry` with `gate: always` and `on_ran: no_hook`); crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/mod.rs:L106-L125 (`struct Row` plus `into_entry`, with the same `gate` / `on_ran` defaults).
- What is rotten: the transforms table declares `destroys` per row; the checks table hard-codes `FactSet::NONE` inside `transform` and `stamp` (L75-L101), which the module doc at L11-L13 defends by the argument "none moves where a binding's storage lives after the drop plan is drawn". That argument is a fact about this table's order, and nothing in the type says so. A `transform` added after `drop_insertion` that does move storage inherits `NONE` silently.
- Why it will hurt: the row grammar and its defaults are written twice, and the one place where it matters (what a row destroys) differs between the two tables for reasons held in a comment.
- Do this instead: one `Row` builder in `pass/` (kernel side, shared by both tables), with `destroys` a required field in both tables, and the checks table writing `destroys: FactSet::NONE` on each row so the claim is visible at the row that makes it.
- Kind: DUPLICATE and LAYER.
- Size: OWN COMMIT.
- Checked: both builders read. Certainty of the duplicate grammar: 90%. Certainty that a later storage-moving check row would be wrong today: 30%, so this is a design hazard, not a live fault.

### 9. A test module declares its own copy of the production prefix, with a doc that claims it is the production prefix
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps.rs:L1076-L1078 (`/// The prefix of every local this pass mints for an owned argument.` / `const TEMP_PREFIX: &str = "own$arg$";`), used at L1099. Canonical: crates/0-base/axle_hir_core/src/naming/temporaries.rs:L18 (`OWN_TEMP_PREFIX = "own$"`), L40 (`format!("{OWN_TEMP_PREFIX}arg${local}")` as the producer). Second copy: own_arg_temps/super_args.rs:L65 (`starts_with("own$arg")` literal).
- What is rotten: the production name is built by `naming::…` in `temporaries.rs`. The test copies the literal and calls it the prefix "this pass mints". If the naming function changes, the tests keep passing on the old literal and the filter at L1099 counts nothing. This is the doctrine's "green check on broken code" in a small coat.
- Why it will hurt: rename the `arg$` segment and the own_arg_temps tests stop finding their temporaries, count zero, and pass the `assert_eq!(named_arguments(..), 0)` cases for the wrong reason.
- Do this instead: `use axle_hir_core::naming::…` the producer function and call it in the test to build the expected name, or filter with `naming::OWN_TEMP_PREFIX` the way `held_views_tests.rs:L3` does. Delete the const.
- Kind: DUPLICATE and WORDING (a doc claiming the wrong owner).
- Size: FIXUP.
- Checked: own_arg_temps.rs grep for TEMP_PREFIX and OWN_TEMP_PREFIX; naming/temporaries.rs L18-L58 read. Certainty: 95%.

### 10. Closeable branch-joining and frame-reporting are each written twice in the same file family
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check/flow/expressions.rs:L59-L74 (`arms`) and L79-L90 (`type_arms`); closeable_check/flow.rs:L110-L119 (`leave_frame`) and L130-L138 (`report_held`).
- What is rotten: `arms` and `type_arms` are the same loop ("each arm from the entry path, join the exits, keep the entry if no arm exists") differing only by a guard; `leave_frame` (pops one frame, reports `holds`) and `report_held` (walks frames at or above a floor, reports `holds`) differ by a range. The join is also written in `control_flow` for the ternary (L40-L49) and `optional_operand`. Four joins of the same kind in one walker.
- Why it will hurt: a fix to what an unreached arm contributes (the `if !selection.arms.is_empty()` guard) must be made in two loops; the next ternary edit makes it three.
- Do this instead: `fn join_branches(&mut self, entry: &Path, branches: impl Iterator<Item = impl FnOnce(&mut Self)>)`; `report_frames(&mut self, frames: impl Iterator<Item = &Vec<Binding>>)` shared by `leave_frame` and `report_held`.
- Kind: DUPLICATE.
- Size: FIXUP (local to the closeable folder, no behaviour change).
- Checked: the four functions read at the lines given. Certainty: 80%.

### 11. Two refusals in `lent_launch` are the same loop with two messages, and the dedupe set is passed around by hand
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check/lent_launch.rs:L196-L217 (`refuse_if_leaves`), L219-L238 (`abandoned`).
- What is rotten: both collect the borrowed locals of a handle, sort them, skip any already in `self.refused`, look up the local's name, and push one `SemanticError`. Only the error constructor and the span differ. The sort is there for determinism of the diagnostic order and is written twice, once with a comment and once without.
- Why it will hurt: the next refusal (a third way a borrow leaves the frame) copies the loop a third time, and the dedupe rule ("each local is named once") is enforced by whichever copy remembered to call `insert`.
- Do this instead: `fn refuse_borrowed_locals(&mut self, locals: impl IntoIterator<Item = LocalId>, error: impl Fn(&str) -> SemanticError)`, which owns the sort, the dedupe and the naming; both sites become one line each.
- Kind: DUPLICATE.
- Size: FIXUP.
- Checked: both functions read. Certainty: 85%.

### 12. `Recorded` is matched and both arms are dropped: a verdict in the closeable loop walker that nobody reads
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check/flow/loops.rs:L130-L144 (`leave_loop`): the `let Some(target) = self.loops.innermost() else { ... }` at L133, then `match self.loops.record(jump, self.path.clone()) { Recorded::InLoop | Recorded::OutsideEveryLoop => {} }` at L139-L142.
- What is rotten: the `let … else` already answers "is there a loop", so `record` returns `OutsideEveryLoop` in a branch the code cannot reach, and the match discards it. The comment at L140 ("`innermost` answered above") admits the second question is the first one asked again. The `match` exists only to make the compiler accept a `#[must_use]` value, which means the kernel type is `must_use` for a reason this caller ignores.
- Why it will hurt: a future edit that moves the `innermost` check below `record` loses the guard without a compile error, because the match is exhaustive on both arms.
- Do this instead: `self.loops.record(jump, path)` returns a `#[must_use]` `Recorded` the caller `match`es with the two arms doing different things (`InLoop` continues, `OutsideEveryLoop` diverges), and the `innermost` check goes away.
- Kind: UNREADABLE.
- Size: FIXUP if the kernel type already has both arms; OWN COMMIT if the kernel signature changes.
- Checked: loops.rs L107-L144 read; the `Recorded` definition in `axle_sema_kernel/src/dataflow/loop_jumps` not opened. Certainty: 70%.

### 13. The three ownership alias walkers each copy the same decl-and-assign rebinding hooks around the shared tracker
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/launch_borrow.rs:L137-L139 (`rebind`), L156-L170 (`visit_stmt` decl, `visit_expr` assign); receiver_move.rs:L187-L190 (`rebind`), L206-L211 and the tail of `visit_expr` (decl and assign again); borrow_escape.rs:L352-L365 (`visit_stmt` decl, `rebind` through `carried_by_a_local`).
- What is rotten: the module doc of `place_aliases.rs` says "the bookkeeping is decided here, once". It is decided once for the set, but each of the three visitors still re-derives "a `VariableDecl` binds its local to its initialiser, an assignment to a local rebinds it" and calls `rebind` itself, with the three `rebind` helpers differing only in which "places" function they call.
- Why it will hurt: the rule for which statements rebind is now in four places. A new binding form (a `let` pattern, a destructuring) must be taught to each visitor, and one of them will miss it, which is a missed alias and a missed escape.
- Do this instead: `AliasWalk` gets a default method `bind_from_statement(&mut self, stmt)` and `bind_from_assignment(&mut self, assign)`, implemented once; each visitor supplies only `places_of(&HirExpr) -> Vec<Place>`.
- Kind: DUPLICATE.
- Size: OWN COMMIT.
- Checked: place_aliases.rs L1-L200 read (the trait and the tracker); the three `rebind` and `visit_stmt` bodies read. Certainty: 65%, because each visitor has a different `places_of`, so the duplication is partly intended.

### 14. The `run_pre_check` and `run_post_check` names are used twice, once as a method that only times a call and once as the free function that does the work
- Where: crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs:L~142-L155 (method `run_pre_check`, `timed(prof, "pre-check", …)`), L~262-L275 (`run_post_check`); crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/mod.rs:L147-L170 (the free functions of the same names).
- What is rotten: two functions, same name, same arguments in spirit, one a thin timing wrapper over the other. A reader following `run_pre_check` in `run()` lands in the wrapper, then has to know that the real table is one module away.
- Why it will hurt: the next pass added to the pre-check table is found by grepping `run_pre_check`, which returns the wrapper first.
- Do this instead: the method keeps its name and the free function becomes `run_pre_check_table`, or the timing moves into `transforms_schedule::run_pre_check` and the method disappears.
- Kind: UNREADABLE.
- Size: FIXUP.
- Checked: both pairs read. Certainty: 90%.

---

## Not proven, or not worth a commit

- `flow/walk/branches.rs` `walk_loop_fixpoint` accumulates `exits` and `tested_exit` inside the settle closure on every turn, so break states from superseded turns join the exit. This over-approximates (conservative direction), so it is not a defect. It is a design question for the owner of the loop walk, not a finding.
- `caller_reach/reach.rs` `may_rebind` memo (L77-L91): the cache key is the field part, the miss and hit produce the same answer, so no finding.
- `checks_schedule.rs` `drop_insertion` `on_ran` comment (about later rows clearing the drop plan) against the checks table doc that says no later row moves storage: the two are compatible only if `shared_trait_destroy` never moves storage. Not verified; low value.
- findery `duplicates` also listed a `pre_check_schedule` defined at two offsets in `pre_check.rs`. The file has one definition (L61). The index is stale there; not reported.
- Long-line sweep over the slice: the only lines over 120 characters in added Rust are test sources and the ASCII diagram in `synth_destructors/runtime_class.rs:L13-L14` and doc tables in `teardown_set.rs:L10,L13`. Not a readability finding worth a commit.

## findery queries run (63 total: 53 `search`, 10 `duplicates`)

search 1-12: closeable walk branch loop exit (divergence, paths hir_checks); final_exit solve fixpoint lattice join (similar); flow lattice state merge (review); closeable check walks statements expressions blocks (usage); borrow escape returned reference (usage); launch check captured argument refusal (review); own_arg_temps temporary argument owner decision (refactor); caller_reach reach relation (divergence); synth_destructors teardown set field cleanup plan (review); escape handover joined tasks launches fate (review); returned_choice owning tuples arm_ends release decision (usage); string_array_release disqualify (similar).
search 13-25: final_exit effects release values flow walk (similar); order between passes pass schedule table (code); pass must run after comment ordering (code); refusal not journalled decision record (code); pass imports internals of a sibling pass (usage); hir_checks rewrite the HIR in place (review); dispatch float_mode fp mode stamp (review); param_passing stamp lend dispatch (review); machine_lowering frame release nulling flag classes (review); loops licm load hoist invariance (similar); idioms array idioms recognise move fission (similar); synth destructors shared slots owned string (similar); pipeline program_run transform table tier verdict (code).
duplicates 1-10: hir_checks/ownership/**; hir_passes/memory/**; hir_passes/dispatch/**; hir_passes/concurrency/** + hir_checks/concurrency/**; hir_passes/loops/** + idioms/**; caller_reach + own_arg_temps + escape; string_array_release + string_acquire + synth_destructors; closeable_check + final_exit; hir_checks/ownership/flow/**; pipeline + transforms_schedule + refcount_balance.
search 26-37: AliasWalk implementations (implementations); run_pre_check run_post_check order specs (usage); checks_schedule row check transform stamp (symbol); pre_check_schedule defined twice (symbol); kernel check_order OrderSpec projection (usage); closeable exits break continue leave loop (docs); final exit ends of function releases (docs); final_exit effects model flags (symbol); final exit cfg built nodes (usage); build_cfg unwind cleanups (usage); loop cycle settle_loop_cycle (usage); flow walk loops fixpoint (similar).
search 38-53: dispatch inline trivial splice pass (similar); string acquire rewriter container exception (similar); ownership check mutate receiver read only (similar); own_arg_temps held views (docs); escape walk NoPremises outlives scope (usage); returned choice arms return value (docs); synth destructors enum teardown prune (usage); machine lowering waits normalize hoister name (similar); concurrency launch frame form journal (usage); float mode refusal site journal (divergence); drop flag departure release hoist (docs); licm invariance writes collector (usage); self tail call eligibility rewrite (usage); upsert idiom fuser copy prefetcher (similar); realloc idiom allocation expr site (similar); arm ends join arms (usage).

## Files of the slice I did NOT read

Opened in part or only through findery and grep: hir_passes/memory/own_arg_temps/* (except `super_args.rs` L55-L70 and the `Binder` definitions by grep), own_arg_temps.rs beyond L1076-L1099; hir_passes/memory/caller_reach/* (only reach.rs L37-L120 and grep); hir_passes/memory/escape/* (all except promoter.rs L20-L40 and the collector names), escape/handover/joined_tasks/*; hir_passes/memory/synth_destructors/* (all except the names in findery and grep); hir_passes/memory/returned_choice.rs and arm_ends.rs (findery doc only); hir_passes/memory/owning_tuples.rs (findery only); hir_passes/memory/string_acquire/* (findery only); string_array_release/disqualify.rs L52-L76 and mod.rs L1-L50 (not the whole visitor L76-L353); hir_passes/dispatch/* except ctor_inline and factory_inline splicers, float_mode.rs (findery and grep), param_passing/*, inline_trivial, shared_trait_call, bound_dispatch; hir_passes/loops/* (findery only); hir_passes/idioms/* (findery only); hir_passes/concurrency/* except machine_lowering `name` helpers (findery only for machine_clone, native_launch, launch/backing); hir_passes/numeric, redundancy, reach, write_effects, safe_field_narrow, slot_class, peephole, dce, cse, gather_*; hir_checks/ownership/flow/* except walk/branches.rs L60-L155 and the `binding_state`/`dependents` names (findery); hir_checks/ownership/final_exit/effects/values.rs L150-L185 and statements.rs (read), effects/model.rs, flags.rs, mod.rs (names only); hir_checks/ownership/closeable_check/release.rs, resource.rs (findery doc only); hir_checks/ownership/borrow_escape.rs (findery and the visitor top), receiver_mut.rs (findery), mutate.rs (findery); hir_checks/concurrency/closure_capture.rs, handle_origins.rs (findery names only), double_await, launch_check/frame_form_journal.rs (findery), hir_checks/types/*, traits/*, exceptions/*, flow/definite_assignment/*; pipeline/whole_order.rs, checks_schedule.rs beyond L40-L122 and L200-L240 and L367-L392.
