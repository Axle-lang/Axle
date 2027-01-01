# `drop_insertion`: scope-exit cleanup and the one-release ledger

**What.** `drop_insertion` gives each owned binding its release: for every heap
value a body owns, who releases it and when.

**Why.** Codegen emits releases and never decides them. The answer is written into
the HIR as explicit cleanup statements.

**How to read it.** This page is the entry: the rule, the order, the module map,
the limits. Each `drop-insertion/` sub-page answers one question.

## The rule

| Point | Statement |
|---|---|
| Ceiling | never two releases of one storage: a second claim on a backing is refused |
| Floor | never silently none: storage acquired and released by nobody is reported when the body's ledger closes (`release_audit`) |
| Refusal | a doubt withholds the release, so it costs a **leak**, never a double free |
| Exception | a `HeapShared<T>` binding is *balanced*, not exactly-once: each alias keeps its `RefcountDec`, paired with the `RefcountInc` of `refcount_balance`, and the ledger never sees it |

```axle
let s = make_string();          // owned by s
let p = Point::new();           // owned by p (a heap object)
if (c) { return; }              // exit edge 1: release s, p
                                // exit edge 2 (fall-through): release s, p
```

## Where it runs

It is a mutating row of the blocking-check schedule
(`pipeline/checks_schedule.rs`), not of the transform tables. The row is
`PassTier::Lower`, so it runs at every level, and publishes `SemaFact::DropPlan`.

```text
 refcount_balance ──► drop_insertion ──┬──► shared_trait_destroy
 (inserts the incs      (inserts the   ├──► exception_check   (a generated dtor can throw)
  the releases          releases)      ├──► launch_check      (also requires double_await)
  pair with)                           └──► closeable_check   (the closes it splices into exits)
```

The four rows on the right declare `requires` on it (see
[`overview.md`](overview.md)).

## What the driver does, in order

`driver::run` reads the whole program under a **shared** borrow, then rewrites
body by body under a **mutable** one. Every table is frozen before the first body
is rewritten.

1. Escape analysis must have run. If not, one diagnostic is pushed and the walk
   leaks rather than double-frees.
2. `ProgramFacts::of` derives each whole-program table once.
3. The facts settle enum teardowns and stamp the program: `returned_storage`,
   unwind owners, caller elements, returned arrays.
4. Each body without `carried_body` is rewritten. A body carried from a generic
   stdlib class already holds its drop statements, so a second insertion would
   double-free.
5. The unwind-cleanup sets that are not empty are stamped on their raising nodes.

One body goes through this:

```text
 first_store::fold_into_declarations   `let a : T[];` gets its first store as initialiser
   ▼
 NestedStores::settle_in               reclaimable stores become statements
   ▼
 HandedOnParamBinder                   an `own` param owed until it is handed on → entry local
   ▼
 AllocationSites / StoreSites          what the decision table must answer for
   ▼
 Walker::rewrite_block                 the walk inserts the cleanups
   ▼
 close: exits settled, door marks, hand-overs, written fields,
        close_releases (unreleased storage), close_site_decisions
```

## How to read this set

The pass is split by question, one page each. Read this index for the shape of the
walk, then the page for the question in hand. Each page names the code that carries
its answer. A page that disagrees with the code is a bug in one of them; settle which
before changing either.

| Page | What it answers |
|---|---|
| [`drop-insertion/ledger.md`](drop-insertion/ledger.md) | which release statements exist (the vocabulary), how a storage backing receives one release (`ReleasePlan`, the filing door, `Origin`), the seven withholdings, and the reassignment rules that move a release between names |
| [`drop-insertion/release-owner.md`](drop-insertion/release-owner.md) | who owes the release of each allocation and each store, on which exits, and the floor that refuses a site without an answer |
| [`drop-insertion/withholdings.md`](drop-insertion/withholdings.md) | the seven reasons a binding does not own what it names, and who releases it instead |
| [`drop-insertion/exits.md`](drop-insertion/exits.md) | when control leaves a block, loop or function, which releases run and in what order: the exit frames (`ExitFrames`), the keep and read sets of an exit, the batch order, the never-returning call, and the return path |
| [`drop-insertion/reclaim.md`](drop-insertion/reclaim.md) | the value a store displaces for an owned **field** (`field_store`, `Decline`), an owned **local** (the floor and the flow refinement), and a **string accumulator** |
| [`drop-insertion/drop-flags.md`](drop-insertion/drop-flags.md) | whether the exit release of a name frees its value (`release_by_name`), and the drop flag a local carries when it leaves only on some paths: candidates, stores, splits, parting members |
| [`drop-insertion/elements.md`](drop-insertion/elements.md) | the object an element store displaces in a `T[]` slot: the write-only proof, the one admitted read, and the aliasing answer of `callee_returns` |
| [`drop-insertion/unwind.md`](drop-insertion/unwind.md) | which owned locals a raising site releases on its unwind edge, the interned cleanup sets, and the withheld levels a `try` replays at its rethrow tail |
| [`drop-insertion/off-ledger.md`](drop-insertion/off-ledger.md) | the releases decided outside the one-release ledger: the `Future<T>` launch handle (`CancelFutureHandle`, selection, stores, the unwind edge) and the `HeapShared<T>` balance |
| [`drop-insertion/match-and-value-blocks.md`](drop-insertion/match-and-value-blocks.md) | which `match` arm blocks are scopes the pass cleans up, and the payload binder that takes a partial move out of a `match` scrutinee |

## The walk

```text
 declaration                filing                         frame entry            each way out                   release statements
 let s = make_string();  ──►  file_release(s, plan)  ──►  Walker::exits        ──►  leaving_body   (return)  ──►  StringFree(s)
                              ReleaseLedger::claim        block frame pushed        leaving_loop (break,       DropOwnedObject(p)
                              Granted / Held /            (ExitFrames)               continue)                  ReclaimSlot(a[i])
                              Withheld / Unproven                                    raising (throw, call)      CancelFutureHandle(h)
                                                                                     close (fall-through)       ...
```

Read the diagram left to right. A declaration is filed on the ledger against the
storage it reaches, and the verdict decides whether the binding owns a release. The
block's frame holds that release. Every way out of the frame asks the frames what they
owe, and the statements it emits are the release statements codegen lowers.

## Module map

`hir_passes/memory/drop_insertion/` groups by what a file answers. `mod.rs` is wiring
and the `//!` that states the mutation window; `driver.rs` is the entry.

| Folder | Answers | Files |
|---|---|---|
| `program/` | shared-borrow facts every body reads | `program_facts`, `program_tables`, `collectors`, `returns_fresh`, `return_paths`, `path_verdict`, `callee_returns`, `closure_env`, `join_ownership`, `owned_object`, `fresh_locals`, `enum_teardown_check`, `unwind_owners` |
| `bindings/` | what one body's names own, give away, alias, or hold behind a flag or snapshot | `borrow_alias`, `net_zero_alias`, `moved_out`, `moved_out/`, `call_moves`, `value_positions`, `call_positions`, `departure_doors`, `departure_kinds`, `departing`, `door_marks`, `door_tally`, `beyond_use`, `transferred`, `own_params`, `own_param_binding`, `caller_owned_params`, `surrendered_scrutinees`, `parked_locals/`, `partly_owned_choice`, `explicit_free`, `hand_release`, `null_start`, `sole_use_temps`, `release_by_name`, `classify`, `reclaimable_ty`, `result_names`, `drop_flags`, `flag_candidates/`, `flag_in_place`, `flag_minting`, `flag_statements`, `flagged_stores`, `split_store`, `owner_set` |
| `ledger/` | the release vocabulary and its bookkeeping | `release` (`ReleasePlan` and the one filing door), `release/plan`, `release/inherited`, `release/lookup`, `release/vocab` (`Backed`, `Withheld`, `FieldReader`), `withheld`, `origin`, `release_order`, `release_audit`, `scope`, `rearm` (the release a store re-arms in the declaring block, behind one guard) |
| `decision/` | the release verdict of every owned allocation and store ([`release-owner.md`](drop-insertion/release-owner.md#who-owes-a-site-the-decision)) | `facts`, `heap_site`, `journal`, `sites`, `store_sites`, `table` |
| `walk/` | the per-function walk and its steps | `walker`, `walker_ops`, `rewrite`, `for_function`, `body_facts`, `stmt`, `loops`, `element_store`, `decl`, `bound_storage`, `callee_results`, `branch_owner`, `return_exit`, `throw_exit`, `exit_chain`, `exit_value`, `cleanup_copy`, `block_tail`, `nested_blocks`, `emit_dec`, `exit_retention`, `site_decision`, `inline_elements`, `carried_fields` |
| `stores/` | the stores rewritten before the walk reads the body | `first_store`, `nested_store` |
| `position/` | where a statement stands: its block and index, the store it is, the value it discards | `block_position`, `store_site`, `discarded_value` |
| `reclaim/` | the value a reassignment supersedes (owned locals) | `aliasing`, `local_reclaim`, `local_flow`, `local_cfg`, `shared_reclaim`, `string_reclaim`, `reassign`, `alias_handoff`, `reclaim_scan`, `store_rebind`, `store_generation`, `store_transfer`, `joined_displaced`, `flow_escapes`, `exchange`, `turns/` |
| `fields/` | the value a field store displaces, and the field a `return` takes out of its holder | `field_plan`, `field_store`, `written_fields`, `store_rule`, `accessor_views`, `disqualifier`, `whole_values`, `decline`, `snapshot`, `taken_field` |
| `handles/` | `Future<T>` launch handles | `abandoned`, `stores`, `relaunched` |
| `elements/` | objects held in `T[]` slots | `elem_ownership`, `elem_disqualifier`, `elem_disqualifier/`, `appearance_modes`, `array_aliases`, `taken_element`, `deferred_buffer`, `owned_array_producers`, `param_elements`, `unique_array_params`, `payload_arrays`, `kept_arrays`, `lent_array_params`, `body_values`, `placed_names`, `slot_values`, `element_reclaim`, `candidate_fields`, `scanned_body`, `reclaim_proof`, `element_losses`, `fresh_arrays`, `reclaim_lends`, `slot_shapes`, `slot_departures`, `unrowed_kinds` |
| `unwind/` | which `try` receives a raised class, and what each raising site replays | `still_owned`, `unwind_reach`, `unwind_stamp`, `unwind_withheld` |

## Program-level facts

- `driver.rs` computes the program-level facts under a shared borrow, then makes one
  mutable pass over the bodies.
- `ProgramFacts::of` derives each whole-program table once and lends it to every
  proof that reads it:

  | Table | Derived once, read by |
  |---|---|
  | `OwnedStringFacts`, which holds the callee `OwnershipFacts` | every table of the pass |
  | `CleanMoveIns` (`axle_sema_facts::ownership::clean_move_ins`), the clean move-in temps of every body, solved after the callee verdicts it reads | the element proofs below, `FieldPlan::build`, both `FieldElementOwners` proofs |
  | `ElementTables` (`elements/elem_ownership.rs`): the callee verdicts, the slot tables, the clean temps | `OwnedArrayProducers`, `UniqueArrayParams` |
  | `value_destructors`, the structs that carry a teardown | every body's reclaim and its `own` parameters |

  A body the walk is about to rewrite is read as it stands: `ElementOwners`
  (`walk/body_facts.rs`) derives its clean temps from it, not from the table above.

  Which slots owe a release is one question with one owner,
  `SlotTables::covers` (`elements/slot_shapes.rs`), asked by a declared type:

  | Slots hold | a teardown asks | a producer verdict asks |
  |---|---|---|
  | objects, whether or not their class has a destructor | yes | yes |
  | a trait value | yes | yes |
  | buffers (`T[][]`) | yes | yes |
  | `Shared<U>` / `Weak<U>` | yes | no: a count frees no storage |
  | any of these but a text, or structs with a destructor, laid in a frame's `T[N]` | yes | no |
  | scalars | no | no |

  What a field owns of its payload (an owned `string`, slots no other owner holds) is
  not derived here: `FieldPlan::build` reads `HirProgram::ownership_proofs`, the
  decision `synth_destructors` wrote the destructors from (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/field_payloads.rs`).
- `walk/walker.rs` holds the per-function state the pass threads; `walk/for_function.rs`
  builds it from what the untouched body says (`walk/body_facts.rs`, one type per
  question). The readings it assembles from several program tables — which arguments a
  call moves, what a callee's result hands over, which locals a body moves out — are
  methods of `ProgramTables`, and a unit test over a real program reads them from the
  tables the pass computes (`test_support::with_program_tables`), never from tables it
  rebuilt.
- The frames of the open blocks, the loop bodies and the `try` bodies live in the
  kernel's `ExitFrames` (`Walker::exits`). The walk opens and closes a frame per block
  and enters a region per loop and per `try`; every exit asks the frames for its list,
  and never slices the stack itself. An exit that crosses a `try` copies its `finally`
  there and says so with a `LeaveTry`. See [`../ownership-engine.md`](../ownership-engine.md)
  and [`drop-insertion/exits.md`](drop-insertion/exits.md).
- Two folders carry the reclaim: `fields/` for owned **fields**, `reclaim/` for owned
  **locals**.
- `elements/` carries the third: the object an **element store** displaces.

## Guards

Guard: unit tests in `drop_insertion/` (`tests.rs`, `awaited_tests.rs`,
`exit_paths_tests.rs`, `outlived_names_tests.rs`) and, per topic, the tests beside
each file. The allocation balance of the run samples holds the whole.

## Limits / Uncabled

**Item.** A local released by hand nested in a branch of a `defer` / `finally`
body, or declared outside the block holding it, or stored into in a branch or
after the `defer`; or a name dropped inside a branch that no drop flag serves (a
set a join touches, a binding that does not own fresh storage)

- **State.** The release is taken off the scope stack for the rest of the walk
  (withheld outright for the deferred bodies), so the path that skipped the
  `drop` leaks. An owner of fresh storage dropped in a branch, through its own
  name or a copy, carries a drop flag instead and releases on that path, whether
  or not a store follows; a `drop local` written directly in a `defer` /
  `finally` of the block declaring the local takes effect where the body
  registers
  ([`explicit-drop.md`](../../memory/runtime/explicit-drop.md#what-drop-does-not-do)).
  A later `a = new T()` in the declaring block, or in the block the `drop` was
  written in, re-arms the release, whichever name reaching the value the `drop`
  was written against
  ([`explicit-drop.md`](../../memory/runtime/explicit-drop.md#a-store-after-a-drop)).
- **Where it would plug in.** A ledger that holds a release per path rather than
  per backing ([`ledger.md`](drop-insertion/ledger.md))

**Item.** A call result that may name one of several arguments (`AnyInput`, or
two on two paths), or a call result stored by an assignment

- **State.** Every argument it may name is withheld when the name moves
  (`bindings::result_names`): a leak, never a second release. A result naming
  one argument (`HirFunction::result_alias` is `Input`) joins that argument's
  backing at the declaration, as `let b = a;` does, and a flag serves a move on
  one path
- **Where it would plug in.** a per-path record of which argument the result was
  ([`allocation.md`](../analyses/lowering-stamps/allocation.md#the-result-alias))

**Item.** A field store that `field_plan` declines (an aliased field, a
non-unique store)

- **State.** Designed to leak. The old value is not released.
- **Where it would plug in.** `field_plan` eligibility, once the aliasing fact
  is provable ([`reclaim.md`](drop-insertion/reclaim.md#field-reclaim))

**Item.** A reassignment whose value is not a direct fresh allocation, or whose
function has unmodelled control flow or a non-convergent solve

- **State.** The superseded value leaks. The floor and the flow pass both
  decline.
- **Where it would plug in.** `local_flow`'s shape coverage and the `local_cfg`
  bridge ([`reclaim.md`](drop-insertion/reclaim.md#local-reclaim))

**Item.** A string accumulator that is captured, launched or read in another
shape

- **State.** Left alone, so each superseded string leaks
- **Where it would plug in.** the `string_accumulator` predicate, and a
  per-store release that covers those reads
  ([`reclaim.md`](drop-insertion/reclaim.md#string-accumulators))

**Item.** An element store into a buffer `element_reclaim` refuses (an element
read or alias anywhere, a non-fresh value, an effectful index)

- **State.** The displaced object leaks until teardown; nothing is freed twice
- **Where it would plug in.** the `elements/element_reclaim.rs` rows
  ([`elements.md`](drop-insertion/elements.md))

**Item.** A launch-minted handle that some path reads, or a handle whose
registry index was read as a number

- **State.** Not cancelled. It leaks where a path abandons it, because the owner
  or the withholding decides.
- **Where it would plug in.** `handles::abandoned::abandoned_future_handles`
  (the must-polarity walk)
  ([`off-ledger.md`](drop-insertion/off-ledger.md#off-ledger-releases))

**Item.** A value read out of a parked name by index or field (`self.buf =
b[0]`-shaped reads, `self.f = b.f`)

- **State.** Not counted as parking the name: the read is the value, not the
  name
- **Where it would plug in.** `parked_locals`
  ([`ledger.md`](drop-insertion/ledger.md))

**Item.** A buffer that is only a base of a bulk array statement (the `dst[i] =
src[i]` loop folded to `ArrayCopy`)

- **State.** Not counted as parking: the statement reads and writes elements, as
  the loop did
- **Where it would plug in.** `parked_locals`

**Item.** A `throw E(s)` in a machine whose allocation is bound ahead of the
chain, because something is released at the `throw`

- **State.** The coroutine's handoff of an owned string to the exception
  recognises only a `throw` whose value is the allocation itself, so `s` loses
  its frame ownership and leaks on the paths that do not throw
- **Where it would plug in.** the `Throw` arm of
  `ffi_string_ownership::disqualify` and `release_nulling::ThrowHoist`, reading
  the construction through the temporary
  ([`exits.md`](drop-insertion/exits.md#where-the-value-of-an-exit-runs))

## See also

- [`overview.md`](overview.md): where the pass sits among the transforms and checks.
- [`../ownership-engine.md`](../ownership-engine.md): the kernel that owns the frames and the ledger.
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md): the teardown the releases call into.
