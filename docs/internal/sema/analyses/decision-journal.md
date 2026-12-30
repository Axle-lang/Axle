# The decision journal — what a pass concluded, and what it refused

## What, why, how

Every sema pass decides, for each site it looks at, either to **apply** a
rewrite or stamp, or to **decline** because a premise is missing. Only the
applied decisions show up in the HIR. A declined one leaves a field at its
default, and a default looks the same as a pass that never ran.

The journal makes both outcomes queryable. Passes file a `Decision` to a
thread-local log while sema runs. Two tools read that log: `axle_why` answers
"why was this not done", and `axle build --emit=decisions` writes the whole log.

A journal entry has this shape (illustrative, not a captured output):

```text
pass=bounds_dom  subject=bounds check  node=n42
outcome=Declined(IndexNotProvenNonNegative)
detail: the obligation as posed, e.g. `0 <= i` with `i` unbounded below
unblock: a dominating guard `i >= 0`, or a non-negative literal seed for `i`
```

## The gap it closes

[`lowering-stamps.md`](lowering-stamps.md) describes the facts sema stamps and
codegen reads. `Stamped<T>` carries the pass and the rule behind each — the
positive half of the record.

The negative half had no representation at all. An optimisation that does not
apply leaves its field at the default, and a default is indistinguishable from a
pass that never looked at the node. "Why is this bounds check still here" was
answerable only by re-running the deciding pass in your head.

One facility said otherwise: `AXLE_REL_TRACE` logs both outcomes of every bounds
obligation. The journal is that idea, generalised into a queryable record.

## The record

`axle_sema_decisions`:

```rust
pub struct Decision {
    pub pass: &'static str,       // the schedule label, so one name serves everywhere
    pub function: Option<FunctionId>,
    pub node: Option<HirNodeId>,
    pub subject: Subject,         // BoundsCheck, DivGuard, AllocationTier, …
    pub outcome: Outcome,
    pub detail: String,           // the obligation as posed, or what was missing
}

pub enum Outcome {
    Applied(Reason),    // the same vocabulary the resulting Stamped field carries
    PassChangedProgram, // a whole pass moved the fingerprint; no rule was proved
    Declined(Blocker),  // the premise that was missing
}
```

`Blocker` is the added vocabulary and the point of the whole module: the mirror
of `Reason`. Its variants name the missing premise, for example
`IndexNotProvenNonNegative`, `NoRecognisedLengthAccessor`, `DivisorNotLiteral`
and `BodyTooLarge`. Each answers `what_would_unblock()` (`crates/2-sema/axle_sema_decisions/src/blocker/repair.rs`)
with one imperative line. For a refusal a reader can act on that line is the
premise to supply; an answer that only restates the question sends them back to
the pass's source, which is the trip the journal exists to save.

A refusal that is a choice or a dead end (`ObligationNeverPosed`,
`ProvenButNothingWouldUseIt`, `NothingToDo`, `LoadReadsTheRawSlot`, and the
others whose line opens with `nothing —`) has no premise to supply, and says so
in that line. `Blocker::repair_class()`
(`crates/2-sema/axle_sema_decisions/src/blocker/classify.rs`) decides it with an
exhaustive `match` over the enum, so a new variant cannot compile unclassified;
the repair text is prose, and a test over `Blocker::ALL` fails when a line's
opening and its class disagree. A listing puts the refusals that point at a
premise first, which is what `Outcome::names_missing_premise` asks through
`Blocker::points_at_a_premise()`.

**A verdict names its node.** A per-site verdict filed with `node: None` cannot
be reached by `axle_why fn:<name>`, which is the query a reader actually types.
A verdict about a whole function (inlining) names the function instead, and the
`fn:` query matches on either.

**Three read surfaces, one log.** The MCP tools (`axle_why`, `axle_trace`, and
`axle_own` for why a binding keeps no release) query it, `axle build --emit=decisions` writes it whole, and `axle build --emit=checks`
reads it from the other end. All must open the recorder themselves — `record`
writes nothing while none is live — which the CLI does around the analysis, the
only phase that files (`EmitKind::reads_the_journal`).

**The check inventory starts from the guards.** `--emit=checks` walks the
bodies codegen emits and prints every guard the program keeps in two sections.
The walk (`HirProgram::walk_emitted_bodies`, `crates/0-base/axle_hir/src/query/inventory/emitted_bodies.rs`)
hands each node to `HirProgram::indexed_accesses` and `HirProgram::guard_sites`
with a `BodyPosition` (the function and the loops around the node), and drops
only template bodies. Unreached bodies are dropped earlier, by the pipeline
(`UnreachedBodies::Dropped` for `EmitKind::Checks`).

The text is written by `crates/6-tools/axle_cli/src/pipeline/checks.rs`, from
four small types:

| Type | Role |
|---|---|
| `Inventory` | one program's `HirProgram`, `SourceIndex` and `Verdicts`; renders the header, the two sections and every entry |
| `EntryLine` | the parts of an entry line (position, span, kind word, HIR description), built from an `IndexedAccess` or a `GuardSite` |
| `GuardWording` | the kind word and the "what it checks" line of each `GuardKind` |
| `AccessFacts` | the length source and index sign printed under a kept access |

An entry is placed through `SourceIndex::place_of` (`file:line`) and its text
read back through `SourceIndex::written_at`; a span that points into no file
yields `None` for both, and the entry falls back to `-` and the HIR form.

| Part | Role |
|---|---|
| header | the count kept (and how many of those sit in a loop), the guards outside an indexed access, proven, waived |
| `## kept` entry | `[loop N] function file:line read\|store <text>`: the contract — each benchmark keeps its inventory as `<stem>.checks` beside the source, and `bench_check_inventory` reports a kept site that appears or disappears (`AXLE_BLESS=1` rewrites) |
| lines under a kept entry | the length source and index sign stamped on the access, then every `refused:` and `knows:` verdict the journal filed for it — the log, not compared |
| `## kept` entry after the accesses | a guard outside an indexed access (`HirProgram::guard_sites`): a `realloc` copy, a bulk copy, a loop precheck, a word access — `CopyBounds`, `BulkBounds`, `bounds_prechecks`, `WordGuard` decide them — with what it checks; compared like the accesses, so the inventory's guards add up to the traps the IR keeps |
| `## proven` entry | the access and the stamp that dropped its guard (`Elided by <pass> (<rule>)`) |

A verdict is joined to its access through **three nodes** — the access, its
receiver and its index — because the passes file under the one they reason
about (`relational` under the receiver, `range` under the index's receiver).
An access with no verdict on any of them names the three ids searched. A body
with no source text (the stdlib, a synthesised node) prints its HIR form
(`pretty::pretty_expr`) and `-` for its place.

## Two tiers, and why neither subsumes the other

Instrumenting a pass costs a hook at each decision point, so it covers only the
passes someone bothered to instrument. The sites that carry hooks are picked by
what a silent refusal costs, not by where the code was easy.

| Pass | What it files |
|---|---|
| `escape_promote` | stack or heap, the central question of a language with no GC |
| `range`, `relational`, `bounds_dom`, `bounds_redundancy`, `len_source` | the bounds decisions |
| `drop_insertion` | who releases a value (`Subject::NameRelease`): the choices a type does not settle, applied or refused, and [every release the walk does not file](#the-releases-nobody-files) |
| `own_arg_temps` | a value it could not name, which then leaks (`Subject::NameRelease`) |
| `result_alias`, `retention` | what a function lets its callers conclude about their arguments ([below](#what-a-function-does-with-its-inputs)) |
| `loop_bounds_hoist` | the bounds chain, from premise to verdict |
| `thread_locality` | atomic refcounts |
| `zero_init` | a surviving memset |
| `loop_unroll`, `short_trip`, `trip_count`, `auto_vectorize` | loop shape and vectorisation |
| `div_guard`, `alloc_routing`, `assume_utility`, `inline_decision` | division guards, allocation tiers, inlining |
| `relational/dataflow/width_stamp`, `param_abi_attrs`, `field_len` | width, ABI and length stamps |
| `factory_inline`, `upsert_idiom`, `gather_prefetch`, `self_tail_call` | the transforms |
| `accessor_coalesce` | the `??` it opens and the premise that refused each other one |
| `mersenne_modulo` | every integer `%` it considers: the fold's rule, or the one premise the site lacks ([`arithmetic-folds.md`](../transforms/arithmetic-folds.md#mersenne_modulo)) |
| `realloc_idiom` | every block that allocates an array and releases one: the fold, or the furthest premise of the grow ([`allocation.md`](lowering-stamps/allocation.md)) |
| `array_count_check_downgrade` | two lines per counted allocation, one for the sign guard and one for the size ceiling ([`allocation.md`](lowering-stamps/allocation.md)) |
| `purity` | a memory effect proven, or the first premise a body lacked |
| `nofree` | a function proven free-free, or its own free, or the callee the taint came through ([`purity.md`](effects/purity.md#the-journal-what-a-function-was-proven-or-lacked)) |
| `cold_fn` | a function or an `if` arm made cold, the throwing function that nearly was, and an `if` with two cold arms ([`cold-fn.md`](effects/cold-fn.md)) |
| `tail_call`, `tail_call_post_fault` | a returned call marked or kept, the argument that is not a by-value scalar; one verdict under each of the two rows that run it |
| `loop_invariant_divisor` | a division's divisor proven loop-invariant, or the first premise it lacked |
| `unpredictable_branch` | a data-decided diamond hinted, or the premise a diamond lacked |
| `param_ref_attrs` | each of `readonly`, `writeonly` and `nocapture` asked of a pointer parameter |
| `load_abi_attrs` | a pointer load or binding that earned `!nonnull`, or why it did not |
| `call_convention` | a body-holding function moved to `fastcc`, or the edge keeping it on C |
| `loop_arena_scope` | a loop whose arena storage is confined to one iteration, or the route the first arena value left by ([`loops-and-calls.md`](lowering-stamps/loops-and-calls.md), [`abi.md`](lowering-stamps/abi.md), [`layout-and-dispatch.md`](lowering-stamps/layout-and-dispatch.md#call_convention), [`tail-call-inline.md`](tail-call-inline.md#tail_call)) |
| `launch_check` | each plain function whose frame waits: a state machine, or a stack of its own and the first reason — a declared park with no suspend form, a wait a machine cannot resume into, an unnameable call, or the callee that needs one ([`spawn-backing.md`](../../concurrency/spawn-backing.md#step-1-the-frame-form)) |
| `machine_clone` | each function that waits and that a `spawn` would run: copied into a state machine, or the first thing that keeps it on its stack ([`machine-clone.md`](../../concurrency/machine-clone.md#what-the-journal-says)) |
| `machine_lowering` | each machine: run on the carrier that resumes it, or on a task's stack, and the wait or the callee that needs one ([`spawn-backing.md`](../../concurrency/spawn-backing.md#how-to-read-the-verdict-on-a-program)) |
| the refcount decisions | `param_rc_convention`, `refcount_balance`, below |
| the observer's own `pass/watch` | the observer's own hook |

The hooks sit beside each pass, in its `journal.rs`, `verdict.rs` or `miss.rs`
(or in the decision site itself) under `crates/2-sema/axle_sema_passes/src/hir_analyses/`
and `crates/2-sema/axle_sema_passes/src/hir_passes/`; a search for
`axle_sema_decisions` over those two trees lists them, and a pass named above
files from one of them. `tail_call_post_fault` is the second row of the
`tail_call` hook.

The other tier costs nothing per pass: `PassObserver` (`axle_sema_kernel::pass`)
sits on the loops that drive the schedules — the analyses
(`hir_analyses::schedule`) and the two transform schedules
(`hir_passes::transforms_schedule`) — and reports, for **every one of them**,
whether it ran, was gated out of this pipeline, or ran and left every decision
field as it found it. `axle_sema_passes::pass::watch` is the implementation; the
kernel stays language-agnostic because it never inspects `U`, the caller
supplies the fingerprint (R-09, `check_l0_purity.sh`).

A pass that runs **outside** a schedule is not covered: the observer sits at
the loop that drives a table, so a statement in the driver reaches the journal
as a timing row with no verdict. That is one more reason a pass is a row, which
`check_pass_is_scheduled.sh` holds.

No count of the schedule appears here. The observer's coverage is *every
scheduled pass, by construction*; a number written down beside it is a second
claim about the same thing, and the second one is the one that goes stale.

| | coverage | answers |
|---|---|---|
| `PassObserver` | every scheduled pass, by construction | *which pass stopped touching my program* |
| per-pass hooks | the sites listed above | *which premise was missing* |

The first localises and is total; the second repairs and is deep. Reporting only
the second leaves most of the schedule silent; reporting only the first says a
pass did nothing without ever saying why.

The observer files `Outcome::PassChangedProgram` for a pass that changed the
program, never `Applied(Reason::Conservative)`: a fingerprint proves a change,
not a rule, and `Conservative` means nothing was proven. `Outcome::applied()` is
true for it, so a consumer that counts concluded passes needs no second case;
`--emit=decisions` renders it as `changed-program` with no parenthesised token.

Consumers separate the tiers on `Subject::PassEffect`. The subject is a closed
enumeration rather than a string at each producer, because a misspelled axis
files a verdict no query returns and no reader misses — an empty answer is a
legitimate answer everywhere else in this tool. `Decision::pass` stays a string,
since the schedule table is the single source of those names and a parallel enum
would be a second one to drift against; what holds it is a test asserting every
recorded name is a row the schedule actually ran.

**Where to hook.** At the point a pass *considered a site and concluded* —
recording where it never had a site at all reports the absence of an opportunity
as a refusal. The one exception is a pass that skips a whole function up front
(`len_source`), where the skip is itself the answer a reader needs. Prefer one
hook where the verdict lands over one per exit. A pass with several `return`
paths and one place where its value is stamped is hooked at the stamp, which
covers every path by construction.

**One hook at the verdict covers the paths *through* the walk, not the paths
that never enter it.** `loop_bounds_hoist` files a verdict per access from the
walk that rewrites the guards — which runs only on a loop that passed every
soundness gate. A loop rejected *at* a gate recorded nothing, and the pass was
absent from the journal exactly where it was the one that decided: a reader
asking why a counted loop kept its per-iteration guard saw `range` and
`bounds_dom` decline, which they also do on the same loop when the hoist
succeeds. A gate that returns before the stamping walk needs its own hook, filed
once for the region and anchored at the term the reader has to change (the
loop's bound). It is filed only for a loop whose *shape* qualified: a loop that
was never a hoist candidate is not a missing premise, and reporting one for
every loop in the program buries the refusals someone asked for.

### The releases nobody files

A release `drop_insertion` leaves out is filed `Declined`, through one door
(`drop_insertion/decision/journal.rs`). A value that never had a name never
reaches it, so `own_arg_temps` files that one itself. A value that is released
files no refusal.

```text
 decision table ──┐  (site, store)
 field tables  ───┼─► release_audit ──► journal line
 ledger residue ──┘                 └─► stderr, under AXLE_OWNERSHIP_AUDIT
 walker, flag plan ───────────────────► journal line only
```

| What was refused | Placed by | `Blocker` |
|---|---|---|
| an allocation or store with a declared leak | function and node | one per `LeakReason` |
| a value computed where no name could be given to it (`c ? read(make()) : 0`) | function and node | `TemporaryHasNoName` |
| an allocation no rule claims (also an internal error) | function and node | `NoSingleReleaser` |
| a field a constructor or a teardown leaves | the constructor, or nothing | one per `LeakReason`, or `FieldReleaseNotFiled` |
| the slots of an array released without them, since something else may hold one | function and name | `SlotMayHaveAnotherOwner` |
| the slots of an array field, given up by a store that may bring in another owner's object | function and node of the store | `SlotMayHaveAnotherOwner` |
| a counted handle an exit keeps for a part of its object it hands out | function and name | `HandedOutPartHasNoCount` |
| storage of unstated origin, the ledger's `Unproven` claims | function and name | `StorageOriginUnstated` |
| a name lent storage another owner keeps | function and name | `LoanNoFlagFollows`, `LoanSharedAcrossTurns`, `LoanOwnerEndsFirst`, `LoanTurnsNotHeldApart` |
| a value handed on, on a path, with no drop flag | function and name | `DropFlagRefused` |
| a release a store passes on and the ledger refuses | function and name | `PassedReleaseRefused` |
| a displaced value no reader can release | function and node | `NoReaderTookTheValue` |

- A line about a name opens with it in backticks: `Decision::is_about_name`
  matches that, and `axle_own` joins its unreleased list on it and on the
  declaration's node. Two bindings of one name in one function share the lines.
- A field store's `DisplacedStoreUnplaced` line ends with the `Decline` clause
  that merged into it.
- The detail text is built only while a recorder is live.

### What a function does with its inputs

A caller frees what it was handed back, or an object it built, only on the
callee's word. `Subject::InputFlow` files the word that is missing, once per
function, on the function:

| Pass | Refused when | `Blocker` |
|---|---|---|
| `result_alias` | a path returns something the walk cannot tell from an argument, or from a part of one | `ResultMayNameAnInput` |
| `retention` | a constructor keeps the object it builds; its block then leaks when the constructor raises | `ConstructorParksReceiver` |
| `retention` | the constructor's body was not read | `ConstructorUnread` |

A result that is the same argument on every path is an exact answer, and files
nothing.

### What the finished body releases

`Subject::FinalRelease` files what `hir_checks::ownership::final_exit` reads in a
body once nothing rewrites it ([the walk](../ownership-engine.md#the-walk-that-feeds-it)).
A body with nothing to say files nothing.

| Filed when | `Blocker` |
|---|---|
| the body makes a value and no path gives it back | `NeverReleased` |
| a statement releases what every path released before it | `ReleasedTwice` |
| part of the body was not followed | `BodyNotFollowed` |

### The allocation tier

`escape_promote` files one `AllocationTier` line per heap allocation it meets,
for each of its two stages. The stack stage files `ProvenNonEscaping`, or the
refusal `EscapesFrame` / `HandleClassHasNoStorage`. The arena stage then files
its own verdict for every allocation the stack left on the heap, with a detail
that starts with "the arena":

| verdict | when |
|---|---|
| `ScopeEscapeOnly` | the value leaves its block but never its frame; the detail says whether a destructor is registered for the rewind |
| `EscapesFrame` | the detail names the route that ruled the value out: returned, thrown, kept by a callee, kept by the object it is handed to, parked by its constructor, stored through a parameter or a pointer, stored into a place not tied to the frame, freed by its container's destructor, a branch of a conditional value, crossing to another task, shared or counted, reassigned into an escaping name, held by an escaping container |
| `HandleClassHasNoStorage` | a stdlib handle class |
| `TeardownHasNoDestructor` | the class's teardown does something and no destructor is named to register |

The route is `EscapeRoute`
(`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/frame_escape/route.rs`): each rule of
the frame-escape walk files its own, and an allocation keeps the first one met.
One that escapes only through the reassignment seal or a container edge is
filed as reassigned into an escaping name, or held by an escaping container.

### The tier of an array buffer

`alloc_routing` files the tier of every `new T[n]` and every `T[N](v)` it
stamps, and no other pass files a line for the node. The classifiers
(`decide_new_array`, `decide_array_repeat`) are pure: the scope-exit release asks
them too, before the router runs, so a classifier that recorded would file one
allocation once per question. The router calls
`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/journal.rs`
after each stamp, and the line's `detail` names the tier and the count guard.

| allocation | verdict | when |
|---|---|---|
| `new T[n]` | `FrameConfinedBuffer` | the escape stamp confined it: `StackAlloca` for a literal count that fits a slot, `ArenaBump` otherwise |
| `new T[n]` | `HugeTierExactSize` | a constant payload at or above the huge-page floor |
| `new T[n]` | `DeclaringInitConstCount` | a constant total below the floor: the threshold answering |
| `new T[n]` | `SharedHandleHoldsTheArray` | the buffer sits behind a `Shared<T[]>` |
| `new T[n]` | `SizeNotStatic` | no constant total, so no size-routed tier applies |
| `T[N](v)` | `HugeTierExactSize` or `DeclaringInitConstCount` | the tier its constant size routes to; the detail names it, `StackAlloca` included |
| `T[N](v)` | `BufferStoredInDynamicSlot` | the store into a `T[]` slot must outlive the frame, so the libc heap |

A `new T[n]` outside its frame files a second line, a refusal, naming the
premise the frame placements lacked. The frame's own question is
`HirNewArray::frame_placement` (`crates/0-base/axle_hir/src/expr/memory/new_array.rs`),
read by every site that asks whether the frame can hold the buffer, so the
reason and the placement cannot disagree.

| refusal | missing premise |
|---|---|
| `EscapesFrame` | the shape fits a slot or the arena, but the escape stamp did not confine the buffer |
| `ElementsOwnResources` | an element owns something, and neither the frame's pop nor the arena's rewind walks the slots |
| `BufferGrownByRealloc` | a `realloc` grows the block, and `realloc` knows no arena chunk |

### The refcount decisions

Three passes decide what a `Shared<T>` costs, and all three file what they
refused as well as what they stamped.

| pass | subject | applied | declined (`Blocker`) |
|---|---|---|---|
| `param_rc_convention` | `ParameterRefcountConvention`, one per strong-refcounted parameter, at its function | `NonRetainingAndCallerDominated` | `BodyNotAnalysable` (native / machine / carried), `ParameterOwnsItsArgument`, `ParameterRetainsReference`, `NoObservedCallSite`, `ArgumentNotStable` |
| `refcount_balance` | `AliasRefcountPair`, one per alias binding of an earlier `Shared<T>` local, at its function | `AliasHeldBySource` | `AliasRepointed`, `AliasSourceRepointed`, `AliasReadMoreThanOnce`, `AliasNotReadAsProjectionReceiver`, `AliasSourceReadByConsumer` |
| `thread_locality` | `RefcountAtomicity`, one per refcount site | `ProvenThreadConfined` | `EscapesFrame`, `OpenWorld` |

The first premise that failed is the one filed, in the order a reader would
repair them, so a refusal never hides behind one that is cheaper to fix.
`ParameterRetainsReference` carries the **channel** in its `detail` — returned,
stored, passed on to a call, moved into a spawned task, captured, address taken,
copied into a local. The channel is `capture_channels`
(`axle_sema_facts::ownership::param::capture`), recorded by the same walk that
answers `captured_params`, beside the verdict and never consulted to reach it, so
the keys of the one are exactly the set of the other. `ArgumentNotStable` names
the shape of the first argument that was not a place the caller keeps (a fresh
allocation, a call result, a computed value, read through a field or not) and the
caller it sits in.

The alias verdict is `axle_sema_facts::ownership::rc::alias_pair_verdicts`, which
returns the reason with the answer; `refcount_balance` stamps
`HirLocal::refcount_pair_is_net_zero` from it and files the journal line from the
same value, so the two cannot be two derivations. The facts crate returns data
and has no part in the journal.

`EscapesFrame` on a refcount site says *why the class escapes*: the `spawn` /
`Thread.run` launch whose argument holds it, the signature of the body a launch
runs, the `extern "C"` signature that may hand it to a thread the program cannot
see, or the `Owner.field` edge through a shared or weak handle that closed it
over. The pass records the first cause per class while seeding
(`thread_locality/cause.rs`); the seeds and the closure still only add to the
escaping set, so the cause is bookkeeping beside the verdict and the sentences are
worded only while a recorder is live.

### A refused whole-program summary

A summary built over the call graph falls back to every function's conservative
answer when the graph refuses an edge. The fallback is the same value an unrun
pass leaves, so it is filed: `callee_writes` and `callee_writes_final` record one
`CalleeWrites` line, declined `CallGraphNotBuilt`, with the graph's refusal as
its `detail`.

### What the fingerprint does and does not claim

`axle_hir::integrity::hash_program` is the whole of it, and it lives in `axle_hir`
beside the definitions rather than in this crate: a consumer one crate away
cannot notice that a table was added to `HirProgram`, and would go on reporting
the pass that fills it as inert.

**A decision is stamped at four levels, and the walk reaches all four.**

| level | example | reached by |
|---|---|---|
| expression | `Index::check` | `integrity::decision_fields::for_each` + the node's discriminant |
| local | `HirLocal::slot_class` | `hash_function_facts` |
| function | `HirFunction::uses_arena` | `hash_function_facts` |
| program | `HirProgram::discharged_faults` | `hash_side_tables` |

The expression row is exhaustive over the *stamped* surface, not merely over the
nodes a walk visits. A write site carries a verdict of its own — bounds policy,
count source, index signedness, byte claim — proved against the store rather
than against a load, and it lives on a `HirLValue`, a shape no expression walk
reaches: `for_each` reads it through the `Assign` / `Compound` / `IncDec`
payload. Every kind that carries a decision is paired with the fields it
carries, from `Index::check` to a call's per-argument ranges and unwind cleanups.
A field left out is a stamp the dump does not print and the observer does not
hash — the pass that wrote it reported as having changed nothing.

The last is not a curiosity. A side table keyed by node, function or type is the
shape a decision takes whenever its *absence* has to mean the unoptimised
answer: an un-run analysis leaves the table empty, and empty is the guard kept
and the zero-fill emitted. That safety is bought by writing the decision nowhere
a body walk can see it — so an expression-only fingerprint reports `tail_call`
and `zero_init` as inert on the programs they changed, and the tool that exists
to say which pass did that says nobody did.

**Each struct is taken apart by pattern, with no `..` arm.** A field added to
`HirProgram`, `HirFunction` or `HirLocal` breaks that file until someone
classifies it — the same guardian as an exhaustive dispatcher (CONV-003), and
the same reason the expression enumeration is exhaustive over `HirExprKind`.
The alternative is an annotated dump silent about a stamp and an observer blind
to the pass that writes it.

**A few fields are excluded, and the exclusions are the point.**

`analyses_run` is the per-analysis has-run bitmask, flipped from the schedule's
`on_ran` hook, inside the window the hash brackets. Counting it reports every
analysis in the pipeline as having changed something, whatever it concluded. That
is the same tool broken in the other direction, and harder to notice because it
flatters every pass.

The rest are not decisions:

| Field | Why it is excluded |
|---|---|
| `string_index` | mirrors `strings` |
| `node_ids` | the id allocator's watermark |
| `reserved_types` | empty outside the two passes that bracket filling it in |
| `errors` | derived, and held in a map whose iteration order is not stable |
| `link_libs` | published after the window this hash brackets |

`HirFunction::escapes` is the same exclusion one level down. It is derived from the
body and the classes, and ranked by a numbering that belongs to one compilation.

It **under-reports** by design elsewhere: a rewrite that leaves every stamp and
every shape identical reads as "changed nothing". That is the safe direction for
a debugging aid, which must never claim an effect that did not happen.

### A phase that contains a schedule

A phase that *contains* an observed schedule is not reported itself: filing the
container as well would put "changed something" over the sub-pass that
actually did.

## Cost

`record` takes a closure and runs it only while a recorder is live, so an
ordinary compilation pays one thread-local read per site. The fingerprint walks
the whole program per pass and therefore runs **only** while recording.

The mechanism — the borrow discipline, the nesting refusal, the destructor —
is `axle_common::journal`, shared with the lowering attribution
([`codegen/introspection.md`](../../codegen/introspection.md)). Thread-local
rather than global because the tooling built on this compiles several variants
to compare them, and two runs on two threads must not interleave their records.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Per-pass hooks | only the sites listed in *Two tiers* and *The refcount decisions*; other passes report through `PassObserver` alone (ran / changed) | `record(...)` at the verdict of the pass, see *Where to hook* |
| Rewrite that leaves every stamp identical | reads as "changed nothing" by design (under-report) | none: the fingerprint hashes stamps, not intent |
| Stamp in a field the fingerprint does not hash | the pass reported as inert | `integrity/fingerprint.rs` `hash_function_facts`, `program/table_fingerprint.rs` `hash_side_tables` |

## Guards

| Property | Guard |
|---|---|
| the closure never runs when nobody listens | `test_record_outside_a_recorder_does_not_run_the_closure` in `crates/2-sema/axle_sema_decisions/src/recorder.rs` |
| a closure may ask `recording()` while it is being recorded | `…::test_record_closure_may_query_the_journal_it_is_writing_to` |
| a stamp change moves the fingerprint | `pass::watch::tests::test_fingerprint_moves_when_only_a_stamp_changes` |
| a local / function stamp moves it too | `…::test_fingerprint_moves_when_a_local_stamp_changes`, `…_when_a_function_stamp_changes` |
| a program-level decision moves it | `…::test_fingerprint_moves_when_a_program_level_decision_is_dropped`, `…_when_a_proof_table_is_dropped` |
| recording that an analysis ran does **not** | `…::test_fingerprint_ignores_the_has_run_bookkeeping` |
| a row no toggle reaches reports too | `axle_mcp` `test_trace_row_without_toggle_is_observed` |
| an uninstrumented pass still reports | `axle_mcp` `test_trace_covers_every_pass_not_only_the_instrumented_ones` |
| a refcount refusal names its channel, shape or cause | `param_rc_convention::tests::test_journal_*`, `refcount_balance::tests::test_journal_*`, `thread_locality::tests::test_thread_locality_refusal_names_*` |
| journalling moves no stamp | `…::test_stamp_is_unchanged_by_recording` in `param_rc_convention` and `refcount_balance`, `thread_locality::tests::test_thread_locality_stamp_is_unchanged_by_recording`, `test_journal_stamps_are_unchanged_by_recording` in `purity`, `nofree` and `cold_fn` |
| an effect, free or cold refusal names its premise, and a non-candidate files nothing | the `test_journal_*` tests in `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/purity/journal_tests.rs`, `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/nofree/journal_tests.rs` and `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/cold_fn/journal_tests.rs` |
| a call-shape, attribute or arena-scope refusal names its premise, and a non-candidate files nothing | the `test_journal_*` tests in the `journal_tests.rs` of `effects/tail_call/`, `arithmetic/loop_invariant_divisor/`, `loops/unpredictable_branch/`, `abi/param_ref_attrs/`, `abi/load_abi_attrs/`, `abi/call_convention/` and `memory/loop_arena_scope/` under `crates/2-sema/axle_sema_passes/src/hir_analyses/` |
| a release nobody files is journalled, and a released value files no refusal | `test_release_journal_*` in `crates/2-sema/axle_sema/tests/pipeline/release_journal.rs`, `axle_mcp` `test_own_unreleased_binding_says_why_it_is_not_released` |
| journalling moves no stamp, for those seven | `test_journal_stamps_are_unchanged_by_recording` (`test_journal_stamp_is_unchanged_by_recording` where the pass stamps one fact) in each of those files |
| a hinted branch is a diamond at the shared verdict | `test_select_verdict_names_the_first_premise_a_diamond_lacks` in `crates/0-base/axle_hir/src/stmt/select_diamond.rs` |
| every `Blocker` has a repair | the exhaustive `match` of `what_would_unblock` in `crates/2-sema/axle_sema_decisions/src/blocker/repair.rs`: a variant without an answer does not compile |
| a filed `Blocker` is not listed as unfiled | `test_accounted_for_blocker_is_a_variant_no_site_files` in `crates/7-dev/axle_internal_lint/src/passes/blocker_has_a_producer.rs` |
| a dead-end refusal ranks after one that names a premise | `test_repair_class_agrees_with_how_the_repair_line_opens` and `test_points_at_a_premise_*` in `crates/2-sema/axle_sema_decisions/src/blocker/classify.rs` |
| `Subject::ALL` and `Transform::ALL` list every variant | `test_all_equals_the_enums_own_declaration_chain` in `crates/2-sema/axle_sema_decisions/src/entry/subject.rs` and `crates/2-sema/axle_sema_core/src/transform.rs`, each over an exhaustive `match` |
| a refusal is reachable from `fn:` | `axle_mcp` `test_why_fn_reports_the_bounds_refusal_taken_inside_that_function` |
| a pass that abandons a whole loop still files | `axle_mcp` `test_why_not_names_the_loop_the_hoist_abandoned` |
