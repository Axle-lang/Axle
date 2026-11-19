# Deciders scan — `hir_checks/**` and `hir_builder/**` (2026-11-18)

Scope: one question answered by several deciders. Read-only. Sibling of
[`2026-11-17-ownership-decision-centre.md`](2026-11-17-ownership-decision-centre.md).
Severity: **S1** miscompile / UAF / double free, **S2** wrong or missing
diagnostic or leak, **S3** perf.

Method: `Grep`/`Read` only (findery was not reachable from this agent). Each row
cites what was read. A row marked *unproven* names the sample that would settle it.

---

## 1. Fact table

| # | Fact (plain words) | Deciders | Carrier | Readers | Duplicates | Risk |
|---|---|---|---|---|---|---|
| F1 | Does a value fit a declared slot (let / store / return / argument / field / payload)? | `hir_builder/stmt/var_decl.rs:166` (let), `hir_builder/expr/assignment/mod.rs:129` (store), `hir_checks/types/return_type.rs:60` (return, **late check**), `hir_builder/expr/dispatch/calls/args/signature.rs:181` (`coerce_call_args`), `hir_builder/stmt/super_call.rs:98` (own loop, not `coerce_call_args`), `hir_builder/expr/mem/struct_literal.rs:396`, `hir_builder/expr/dispatch/calls/path/enum_ctor.rs:120` | none — diagnostic only; rule set `assignability::is_assignable_dyn` is single | E0001 / E0034 / float→int diag | 7 doors over one rule; the **extra refusals** around the rule are per door | S1/S2 |
| F2 | Plain `new T` flowing into a `Shared<…>` slot (no refcount header) | `assignability/mod.rs:26` called **only** at `var_decl.rs:181` and `return_type.rs:68` | none | E0034 | store (`assignment/mod.rs:129`), argument (`signature.rs:181`, `super_call.rs:98`), struct field (`struct_literal.rs:396`), enum payload (`enum_ctor.rs:120`) do **not** ask | **S1** (header read off unrelated memory — the doc at `assignability/mod.rs:20` says the peel rules accept it). *Unproven*: `x = new T()` into `let x : Shared<T*>`, and `f(new T())` into a `Shared<T*>` param |
| F3 | `return <float>` into an integer slot | `return_type.rs:97` gives `implicit_float_to_int_forbidden`; let/store give generic mismatch | none | diag text | two diagnostics for one refusal | S2 (text) |
| F4 | Argument matches a parameter (overload pick vs acceptance) | `args/resolution.rs:178` `types_compatible` (exact/subclass + nullability), `resolution.rs:164` (widened), `mem/ctor_check.rs:276` (ctor overload, `CallArgument` only, no nullability gate) | none | overload choice | ctor overload ranking does not apply the nullability layer `types_compatible` added | S2 (tie decided by declaration order on `new`) |
| F5 | Callee consumes argument *i* | `axle_hir_facts::ownership::retention::OwnershipFacts::consumes_arg` (single) — read by `ownership/flow/transfers.rs:50`, `ownership/receiver_move.rs:212` | facts value | E0501/E0765 | none — good model | — |
| F6 | Local is an alias of a field of `self` / of a borrowed place | `ownership/receiver_move.rs:120` (`aliases`), `ownership/launch_borrow.rs:76` (`aliases`), `ownership/borrow_escape.rs` (its own, cited by both), `ownership/flow/field_aliases.rs` | per-check `HashMap<LocalId,String>`, flow-insensitive | E0765, E0509, E0513 | **4** trackers; three flow-insensitive, one in the lattice | S2 (missed E0765 ⇒ the double free it guards is S1) |
| F7 | Can this call raise (handler entry edge)? | `ownership/flow/walk/expr.rs:360` (`f.throws` non-empty ∨ native ∨ async), `hir_analyses/effects/may_throw.rs:61` (fixpoint), `axle_hir_facts/src/call/resolve.rs:113` (`throws` non-empty) | `program.may_throw` set **and** `HirFunction::may_throw` field (`axle_hir/src/program/fact_doors.rs:144`, `function_methods.rs:257`) | flow lattice, call_effects, codegen landing pads | 3 deciders, 2 carriers. The flow walker reads the **declared** set, which the stdlib keeps lenient: a stdlib callee with an empty `!` that raises gives no handler-entry edge | S2 (missed E05xx in a `catch`) |
| F8 | Is an allocation a raise site | `walk/expr.rs:379` lists Stack/Heap/Shared, **not** `ArenaAlloc` (falls to `_ => carries_unwind_edge`); `exceptions/exception_check.rs:163` lists all four | — | flow vs E0005 | partial match with `_ =>` | S2 |
| F9 | State at `catch` entry | ownership flow `walk/stmt.rs:181` = meet of raise-site states; closeable `closeable_check/flow.rs:281` = entry + every try release applied (optimistic); definite_assignment `definite_assignment/mod.rs:213` and ctor_field_init `walk.rs:240` = pre-try state | each walker | E05xx, E0760-family (closeable), E0010, E0740 | **3 models** of one edge | S2 |
| F10 | Loop shape (do-while, break/continue, update, for-of header) | ownership `walk/stmt.rs:92-144` (do-while modelled **header-first**), closeable `flow.rs:187-221` (do-while **body-first**), definite_assignment `mod.rs:161-198`, ctor_field_init `walk.rs:205-237`, async_rules `async_check/async_rules.rs:113`, break_continue `flow/break_continue.rs:35` | hand-rolled per walker; kernel used only for the fixpoint (`dataflow::iterate_to_fixpoint`) | all flow checks | **6** CFG readings beside `axle_hir_facts::cfg::descent` (used by one check: `walk/stmt.rs:102` cites it, async_check uses the kernel CFG) | S2 — this is the E0505 loop-break class already seen |
| F11 | Must-assigned set (locals / ctor fields) | `flow/definite_assignment/mod.rs` vs `ctor_field_init/walk.rs` | per-walker state | E0010, E0740 | line-for-line duplicate lattice (`run_branch`/`join`/`leaves_join`) | S2; ctor_field_init's `_ =>` at `walk.rs:362` walks a new short-circuiting expression straight-line ⇒ false *negative* ⇒ null field read (**S1** per its own doc, `walk.rs:305`) |
| F12 | Function terminates | `axle_hir::control_flow::HirBlock::terminates` — `flow/reachable_return.rs:27` and `drop_insertion` | shared method | E0009 | none — good model | — |
| F13 | Catch covers thrown class | `ThrownChain::is_covered` / `HirProgram::catch_closure` (`exception_check.rs:23`) | by `TypeId` | E0005, codegen catch | shared | — |
| F14 | Callee charged for its `!` set at `new` | `exception_check.rs:171` (`allocation_ctor_fid` else class first ctor) | stamp on node | E0005 | flow's raise-site at `walk/expr.rs:380` reads the same stamp | — |
| F15 | `own self` receiver runs user `drop()` | `receiver_move.rs:89` reads `param.ownership.retains_argument()` + `finalization.runs_user_code()` | declared | E0788 | declaration, not a callee verdict — fine | — |

Partial matches with `_ =>` on HIR dispatch in the region (CONV-003), excluding
`HirVisit` default arms that only delegate to `walk_*`: `ctor_field_init/walk.rs:362`,
`exceptions/exception_check.rs:193`, `flow/bool_condition.rs:52`,
`ownership/flow/walk/expr.rs:387`, `ownership/flow/transfers.rs:347`,
`types/range_check.rs:76`, `unsupported_features.rs:143`. The two that decide a
fact rather than skip a node are `walk.rs:362` (F11) and `walk/expr.rs:387` (F8).

Setters: no check in the region stamps a field (checks return diagnostics), so
CONV-040 has no subject here except F7's two carriers, which live outside the
region (`hir_analyses`).

Codegen / LSP: no re-derivation of F1/F5/F7 found (`Grep` for
`is_assignable|is_subclass_of|retains_argument|throws.` over `3-codegen`,
`5-*`, `6-tools`); the LSP reads `throws` only to render it.

---

## 2. Ranked consolidation

| Rank | Single decider | Removes | Guard |
|---|---|---|---|
| 1 | **Slot-boundary check door** `LowerCtx::check_into_slot(value, slot, AssignContext, span)` beside `coerce/into_slot.rs` (which already unifies the *shape*); it runs `plain_new_into_shared`, the float→int diagnostic, then the rule | F2 hole at store / arg / field / payload, F3 text split; `var_decl.rs:166`, `assignment/mod.rs:129`, `super_call.rs:98`, `struct_literal.rs:396`, `enum_ctor.rs:120` become calls. The `return` door stays a late check only if the builder cannot know the return slot — it can (`lower_into_return_slot`), so it moves too | `compile_fail` samples: `new T()` into a `Shared<T*>` via store, argument, field, `super(...)`; each red today if F2 holds |
| 2 | **One CFG reading for the checks**: the flow walkers walk `axle_hir_facts::cfg::descent` (loop frames, break/continue, do-while, try edges) and keep only their transfer function | F9 + F10: six hand-rolled loop/try models, the do-while header-first vs body-first split | a do-while + `break` + `catch` sample per check (E0505, closeable, E0010, E0740) |
| 3 | **One must-assigned engine** over a key type (`LocalId` / field path) shared by definite_assignment and ctor_field_init, exhaustive on `HirExprKind` | F11 duplicate and the `_ =>` at `walk.rs:362` | unit test: a field assigned only inside a short-circuit rhs (`??`, safe navigation) must stay unassigned |
| 4 | **One raise-site predicate** in `axle_hir_facts::cfg::unwind` taking the resolved callee: answers from `may_throw` where the window allows, else declared set + native/async, and covers every allocation variant | F7 third decider, F8 `ArenaAlloc` gap; collapse `program.may_throw` / `HirFunction::may_throw` to one carrier (outside region — hand to the `hir_analyses` scan) | sample: consume in `try` before a stdlib call with an empty `!` that raises, read in `catch` ⇒ E0501 |
| 5 | **One place-alias tracker** (`ownership::projection` already owns `field_path`) used by receiver_move, launch_borrow, borrow_escape, flow | F6 four trackers; makes the three flow-insensitive ones agree with the lattice | E0765 through a local rebound in one branch only |
| 6 | Overload ranking for `new` calls `resolution.rs` instead of `ctor_check.rs:276` | F4 nullability gap | two ctors `(C)` / `(C | null)` with a nullable argument |

---

## 3. Summary

- Facts tabled: 15. Duplicated deciders: 8 (F1–F4, F6–F11). Single-decider and
  sound: 4 (F5, F12, F13, F14). Partial `_ =>` matches deciding a fact: 2.
- Hand-rolled control-flow walkers beside the kernel CFG: 6.

Top 5 risks:
1. F2 — `plain_new_into_shared` asked at let/return only; store/argument/field/payload unasked — `hir_builder/expr/assignment/mod.rs:129`, `hir_builder/expr/dispatch/calls/args/signature.rs:181` (S1, unproven).
2. F11 — `ctor_field_init/walk.rs:362` `_ =>` walks unknown short-circuit expressions straight-line (S1 by its own doc).
3. F10/F9 — six CFG readings; do-while header-first (`ownership/flow/walk/stmt.rs:105`) vs body-first (`closeable_check/flow.rs:194`); three catch-entry models (S2).
4. F7/F8 — flow raise edge from declared `throws` (`ownership/flow/walk/expr.rs:360`), lenient in stdlib; `ArenaAlloc` missing at `:379` (S2).
5. F6 — four field-alias trackers, three flow-insensitive (`receiver_move.rs:120`, `launch_borrow.rs:76`) (S2→S1).

---

## 4. Verdicts after the first two consolidations

- **F2** — probed at the store, argument, field, enum payload and `super(...)`
  boundaries with a `Shared<T>` slot: every one already refused the plain `new`,
  with the generic E0001, because the rule set only accepts the pair when the slot
  keeps the redundant owning layer a *return type* carries. No source spelling
  reached the layer elsewhere, so the S1 was not reproducible. The decider is
  now one: `slot_fit::fit_to_declared_slot` (E0034 with the `share new` hint at
  all seven boundaries).
- **F11** — the `_ =>` at `ctor_field_init/walk.rs:362` shadowed no live variant
  (every conditional expression was listed), so it was a latent hole, not a live
  S1. Both checks now ride `flow/assignment_flow.rs` with an exhaustive match.
  The two checks disagreed on one policy, `match` fall-through; the shared walk
  keeps the pre-`match` state as a survivor.
- **F8** — `ArenaAlloc` is not "missing" at `ownership/flow/walk/expr.rs:379`: it
  reaches `unwind::carries_unwind_edge`, which keeps the raise edge, so the flow
  walker is more conservative for an arena allocation than for the other three,
  not blind to it. Still open as an imprecision with F7.

---

## 5. Verdicts after the flow, raise, alias and overload lots

- **F10 (loops).** The do-while split was real and observable: the ownership
  walker read the test on the state the loop was entered with, so a binding
  consumed before the loop and re-initialised by the body was refused (E0501)
  at the test. `axle_hir_facts::cfg::loop_parts::LoopParts` now decides which
  end of the cycle the test sits on and whether it can end the loop; the
  ownership fixpoint and the Closeable walk read it. `break_continue`,
  `async_rules` and the two assignment flows were not moved: the first two
  ask no state question, the last two sit in the file another change owns.
- **F9 (catch entry).** Three models remain, and they answer different lattice
  questions: ownership joins the raise-site states (a may-consume question);
  Closeable applies every release of the `try` to the entry state, deliberately
  optimistic so a `close()` written after a call that may throw is not refused
  (`try (…)` is the form that covers it); the assignment flow keeps the
  pre-`try` state, the safe side of a must-assigned question. Moving Closeable to
  the raise-site join would refuse programs its page accepts by design, so it
  stays; the verdict is the page's.
- **F7/F8 (can a call raise).** The check window cannot read `may_throw`: the
  analysis runs after the checks. The declared set is the available fact, and
  `cfg::unwind::raises_into_a_handler` is its one reader, with
  `callee_may_raise` naming the functions whose declaration is not the whole
  truth (native, async, carried body — where the stdlib's lenient `!` sets live)
  as keeping the edge. The arena tier now goes through the same constructor
  question as the other three. The two stored carriers of `may_throw` remain
  (cleanup ledger HIR-10: the node flag is serialised).
- **F6 (alias trackers).** Reproduced: a local rebound on one path only lost its
  alias on both, so E0765, E0509 and E0513 went unreported (three samples, each
  accepted before the fix). The three source-order trackers share
  `ownership/place_aliases.rs`, which clears an alias only on a path that cannot
  be skipped. The lattice's own tracker is branch-aware already. Not followed:
  an alias bound later in a loop body than its read on the next turn.
- **F4 (`new` overloads).** The constructor already refused ties as E0774 by
  design; the fit of one argument to one parameter, null layer included, is now
  `resolution::arg_compatibility`, shared with method overloads. No diagnostic
  moved; two samples pin the null-layer reading.

---

## 6. Verdicts after the alias and handler-entry lots

- **F6 (alias trackers, the rest).** Reproduced: an alias bound at the end of a
  loop body, read by an escape at its start, was not followed, so E0765, E0509
  and E0513 went unreported (three samples, each accepted before the fix; the
  E0765 one exits 127 at run time, the double free). `PlaceAliases` now walks a
  loop body until the bindings a turn leaves are the ones it started from, and
  reports a refusal found on two turns once. The lattice's `field_aliases` rides
  the same tracker through a second reading, the place *every* write bound the
  local to; that reading also stopped a `let` from an alias already rebound
  inheriting the field, which refused a valid `drop` with E0506. One tracker
  remains, two readings, each with its direction stated.
- **F9 (catch entry).** The three models stay three, because they answer three
  lattice questions, but each is now a policy the lattice states once:
  `HandlerLattice::HANDLER_ENTRY` in `axle_sema_kernel::dataflow::handler_entry`,
  `JoinOfRaisingSites` on the ownership `State`, `StartOfTheBlock` on
  `MustAssigned` (so E0010 and E0740 / E0777 read one), `AfterEveryRelease` on
  the Closeable `Path`. Each walker hands its observation of the protected block
  to `ProtectedBlock::handler_entry`, which reads only what the policy needs and
  refuses, as a value, a policy whose observation was not made.
  `HandlerEntry::leaning` names the direction: the first two toward refusing,
  the Closeable one toward accepting. No diagnostic moved. The loop half of the
  row (`break_continue`, `async_rules`, the assignment flow) stays open.

---

## 7. Verdicts after the loop-reader lot

- **F10 (loops, the rest).** Every check that walks a loop now reads its order,
  its exit and its update off `LoopParts`, which also states where a loop's own
  jumps are written: in its body alone. The lowered program already had it so —
  codegen opens a loop's `break` / `continue` blocks around the body, and
  evaluates the test and the update outside them; a `break` in a `for` update
  leaves the loop around it.
- **The assignment flow (E0010, E0740).** It walked a `for` update under the
  body's end state, blind to the `continue` that reaches the update with less:
  a read there of a local the `continue` skipped went unreported and compiled
  to a read of an uninitialised slot (one `compile_fail` sample, accepted
  before). It also kept only the zero-iteration path out of a loop, so an
  assignment before the only `break` of a `while (true)`, or before a
  `do … while`'s `break`, did not survive the loop: E0010 and E0740 refused
  valid programs (two `compile_pass` samples, refused before). The walk now
  collects the state of every `break` and `continue` and reads the exit and the
  latch as their meet; the back edge adds nothing to a must-assigned set, so one
  walk is the fixpoint.
- **`break_continue` (E0008, E0013).** It counted a `while` / `do … while`
  condition as the loop's own and a `for` test as the enclosing one's. Now the
  test and the update are both outside the loop. No source program moves: a
  condition must be `bool`, and an expression that carries a jump is `void`
  (the parser refuses a value after a statement in a block expression), so only
  the `for` update — any type — carries one, and that was already read right.
  The hand-built test that pinned the old reading was inverted.
- **`async_rules` (E0721).** Its loop is the statement, not the cycle: the
  state machine keeps a loop statement in one arm, so an `await` in a `for`
  init, which runs once, is refused like one in the body. It keeps the
  exhaustive walk of the statement; a `compile_fail` sample pins the init.
- **Siblings.** The Closeable walk read a jump in a `for` update as the inner
  loop's, so a `break` there that leaves the outer loop skipped a `close()`
  unreported (E0511; one `compile_fail` sample, accepted before, and its binary
  confirms the break leaves the outer loop). The ownership walk opened its jump
  collector before the test; it now opens it around the body, which no source
  program can tell apart.
- **F12 (terminates), a sibling.** `HirBlock::can_break` treated a nested loop
  as swallowing every jump in it, its update's included, so a `while (true)`
  whose only way out is a `break` in a nested `for` update was read as
  divergent: a non-void function ending there passed E0009 and, built, never
  returned (one `compile_fail` sample, accepted before; the binary hung). The
  jump search now looks into a nested loop's test, update, init and iterable,
  and keeps only its body's jumps as its own.
- **Open.** The jump collector itself is written three times (ownership,
  Closeable, assignment flow); it belongs in the kernel. `drop_insertion`,
  which places the releases a `break` owes, was not read for the update
  case: it is another lot's.

## 8. Verdicts after the schema-bump bundle

- **F7/F8 (the carriers of "may raise").** Closed. The two stored carriers the
  §5 verdict left in place are gone: the program set without a wire change, the
  node bool with the v85 bump. `HirFunction::escapes` is the one fact;
  `HirFunction::may_throw()` and `HirProgram::may_throw_for` read it. The check
  window still cannot read it (the analysis runs after the checks), so
  `cfg::unwind::raises_into_a_handler` keeps the declared set, as §5 states.
- **The write door (B3).** `fact-write-outside-setter` covers the expression
  payloads `HirIndexExpr` and `HirLValue::Index` through the patterns that reach
  them, derived from `axle_hir`'s enum declarations; three fixtures, the two
  rejections seen red with the binding disabled.
