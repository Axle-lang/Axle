# axle_sema_facts

**Layer L2** — the facts several pass families of sema read, derived once.

Depends on `axle_common`, `axle_diagnostics`, `axle_hir_core`, `axle_hir`, `axle_hir_exports`, `axle_interval`, `axle_sema_kernel`, `axle_sema_ownership`.
Never on `axle_sema`, `axle_sema_core`, `axle_sema_lowering` or
`axle_sema_passes`: this layer sits **below** every pass family.

---

## What a fact is here

A **fact** is the answer to one question about a whole program, computed by
walking the HIR, that more than one pass needs and that must come out the same
every time it is asked.

"Does this callee keep the buffer I pass it?" is a fact. So is "which locals does
this body write", "what place does this expression name", "which body does this
call site enter". None of them is visible from a single node: answering means
resolving a call target, or following a chain of projections, or saturating a
property along call edges until it stops growing.

Three things a fact is **not**, because the distinction is what keeps this crate
coherent:

- **Not a verdict.** A verdict — `DivGuard`, `PointerNullability`, `SlotClass` — is
  stamped as a *field on the node it is about* and lives in `axle_hir_core::verdict`.
  A consumer holding the node holds the answer, and the two cannot come apart. A
  fact here is computed on demand from a program and keyed by nothing.
- **Not a decision.** A pass that decides how something will be emitted, or
  rejects a program, is a pass. This crate only answers.
- **Not a convenience.** Nothing is here because two callers happened to want it.
  It is here because two callers answering it *apart* would be a bug.

## Why the answers must agree

This is the whole reason the crate exists, and it is not a tidiness argument.

Sema decides and codegen transcribes. The decisions these facts feed are
overwhelmingly **removals**: do not register this cleanup, elide this bounds
guard, fold this value, keep this allocation off the heap. Two passes deriving
one fact independently drift, and the drift does not show up where it happened:

- `retains_arg` read one way makes the caller release a block the callee still
  holds — a double free, on a caller line that did nothing wrong.
- A missed alias in the drop cluster registers a *second* cleanup on one
  allocation — the same double free, from the other side.
- An under-reported write lets a value be folded that the running program
  changes — a wrong constant, then a wrong bounds proof, then an unguarded
  out-of-bounds access.

None of those reddens a test that was not written for it. The single source is
what makes the class unrepresentable rather than merely unobserved.

## Direction of conservatism

Every module states its own at its `//!`, because none of them is symmetric and
the two failures are not comparable in cost. The general shape:

> These facts gate removals, so **over**-reporting costs an optimisation and
> **under**-reporting costs correctness.

Concretely: anything unrecognised widens the retained set, every classifying
match is total with no wildcard arm (a new HIR variant breaks the build rather
than falling into "nothing happens"), and a callee this crate cannot *name* has
its arguments marked retained where they stand. A module that departs from that
shape says so, and says which failure it opens instead — `call/suspending` is
the one that does: it gates a **rejection**, so what its unknown answers open is
a program accepted that should have been refused, and the argument for the
direction is at its own `//!` rather than here.

---

## What is in here

### `call/` — which body does a call site enter

The one call-site → body resolution, and the graph built from it.

| Folder | Holds |
|---|---|
| `graph/` | `edge`, `from_hir`, `param_index`, `sites`: the graph and its build |
| `resolution/` | `resolve`, `trait_rows`: which body a site enters; `released`: which `drop()` a release may run |
| `suspending/` | which calls can park the frame that makes them |
| `writes.rs` | what a call may write in memory its caller sees |

Every module is re-exported by `call`, so a path reads `call::resolve`, never
through the folder.

`trait_rows` derives the bodies a trait slot can run (`build_table`, keyed by
`(trait, class)`, and `TraitRows`, which adds the coercion boxes), so a consumer
can expand a `CallEdge::TraitSlot` into one edge per declarer.
`resolve_target` maps a `HirCallTarget` to a `CallEdge`; `CtorIndex` answers
class → constructor, `FunctionIndex` maps a `FunctionId` to its node position,
and `ParamIndex` flattens `(function, parameter)` pairs to node numbers so the
kernel's fixpoint engines never learn what a node stands for (R-09).
`from_hir::build` walks every body — a `Call` expression, the constructor an
allocation runs, and the base constructor a `super(...)` statement runs — and
returns the `CallSites` graph plus, per function, the sites it could **not**
resolve and the **sites that let an exception out**. The graph answers "does
this body reach `g`"; `tainting` answers "can what `g` raises get past this
body where it calls it" — a resolved site whose callee's `!` set is not fully
caught by the `catch` clauses around it, which is the relation a taint travels
along and the reason a `try`-wrapping helper leaves its callers clean.

The refusal is the design. `CallEdge` reports *why* a resolution missed —
`UnresolvedBody`, `UnresolvedCtor`, `TraitSlot`, `Opaque { fn_abi }` — instead
of collapsing to `Option<FunctionId>`, because the conservative direction
belongs to the fact being proven and not to the graph: `may_throw` wants an
unknown callee to mean *may throw*, `nofree` *may free*, `termination` *may not
return*, and the parameter store-away scan has no safe answer there at all. One
default here would hand one pass's direction to all of them. What an edge
*carries* is a fact, not a verdict: `Opaque` names the callee's ABI where its
type gives one, and the consumer decides what a C function pointer means for
it.

`suspending/` is the one product of this graph that is a **fact** rather than an
edge list: `derive` seeds the plain bodies whose own frame leaves it and closes
the set over the caller edges, so the question it answers — "does this frame
park?" — is transitive, and the distance between a caller and the suspension is
irrelevant. `from_hir::build` takes that as a named `EdgeSemantics`: under
`CallerFrameOnly` a `spawn`'s target is not a successor (the task owns that
frame) and neither is a call to a machine (its suspension belongs to the
`await` at its caller). A site the program cannot name answers *does not
suspend*, which refuses nothing an ordinary caller does — and it reaches the
**second set** the same fixpoint carries: no frame that holds such a site, or
that calls one, can be vouched for, which is what a machine refuses.

`derive` answers in two steps, each a finished value. `FrameWaits` says who
waits and who cannot be vouched for. `stack_needs` reads it to name every frame
that cannot be cut into a machine, with the reason or the callee it inherits it
from, and `SuspendingFrames` holds the two.

`writes` is the second fact over the graph: `summarise` labels each function
with what a call to it may write in its caller's memory (`CalleeWrites`:
nothing, scalar stores into named field slots, or anything), seeds every
unpinned node explicitly — a body's own stores by their `StoreShape`, `Anything` for a body
that is not a source body, uses the arena or holds an unresolved site — and
joins the labels up the caller edges. A function `purity` proves to write and
free nothing is pinned: it keeps the bottom its purity proof gives it.

### `cfg/` — control flow inside one body

`descent::descend` is the single HIR body → control-flow-graph descent, generic
over the payload a caller hangs on each node: the kernel owns the graph, the
loop-frame discipline and the `break`/`continue`/exit wiring, and this is the
translation that reads Axle's statements into it. One descent means one reading
of what `try`, `match`, `do`/`while` and a C-style `for` do to control flow.

A `match` is a branch when it is a statement or the tail of a block: its patterns are
tried in turn, and each arm is a path (`descent::choices`). One that an expression reads
is part of the node of that expression.

`unwind` holds which expressions carry an unwind edge and the accessor pair for
the cleanups replayed along it. Three passes touch that list — drop insertion
writes it, machine lowering redirects the local reads inside it onto frame fields,
thread locality stamps the atomicity of what it holds — and none may cover a
shorter list than the others.

### `place/` — what an expression names, and what writes to one

Four questions that look like syntax and are not.

- `HirExpr::peel_transparent` (in `axle_hir`, where the type lives) strips the wrappers that name the *same* place — a
  cast, a reference, a value-position block whose tail is the place — and
  deliberately does **not** strip a projection (`obj.f`, `arr[i]`), which names a
  place *inside* a container. Two spellings that collide here are one
  allocation.
- `HirExpr::root_binding` / `HirLValue::root_binding` (in `axle_hir`, beside the
  `HirExpr::place_steps` walk they fold) follow a chain of projections and
  indirections down to the `Local` or `Param` that backs them, so a mutation or
  an address-take is attributed to the slot it actually reaches.
- `induction::LoopInductions::class_of` (in `place/index.rs`) says how an index
  expression moves relative to a loop's inductions — fixed, affine, or
  unpredictable. The third is the access whose serial `index → load → store`
  dependence an unroll factor exists to overlap.

  The set decides what counts as an induction: `LoopInductions::own` holds the
  loop's own variable only, `LoopInductions::of_loop` also the counters the
  body steps by a literal once per turn.
- `counts::BufferCounts::trusted` projects `HirLocal::static_buf_count` over the
  locals `HirBlock::binding_writes` does not report — the bindings a
  body never re-binds, whose count therefore still names the buffer they hold.
  The analysis that clears the field runs after every transform, so a transform
  proving a range against a count reads this map instead of the field.
  `BufferCounts::of_function` adds the count a split-off function's one caller
  grants an array parameter (`HirFunction::entry_buffer_counts`), refused for a
  parameter the body re-binds, and `receiver_count` answers it for a `Local` or
  `Param` read alike.

Beside those four, two narrower readers of the same questions:
`addr_taken` is the whole-function set of bindings whose address escapes — the
aliasing floor LICM and CSE lean on — and `receiver` the **shallow** root of a
receiver, with the `(root, field)` key a place is addressed by.

The "which locals does a body re-bind" walk itself derives no place and needs
nothing above the HIR, so it lives below this crate, once, as
`HirBlock::binding_writes` — riding `HirVisit` and its exhaustive
`write` enumeration.

### `ownership/` — who owns a value, who keeps it, who may release it

The densest group, and the one where a second opinion is most expensive.

| Folder | Holds |
|---|---|
| `locals/` | `clean_move_ins`, `index_only`, `released_elsewhere`: the locals of a body that share a property |
| `values/` | `escape`, `rc`, `strings`: what an expression's value is to an ownership pass |
| `param/` | what a callee does with a parameter |
| `retention.rs` | how a callee treats an argument |
| `provenance.rs` | who owns what an expression delivers |

Every module is re-exported by `ownership`, so a path reads `ownership::rc`.

- `retention::OwnershipFacts` is built once from the program and answers, for a
  call target and an argument position: does the callee retain it
  (`retains_arg`), does a machine callee frame it (`retains_arg_or_frames_it`), does it
  move into an owned container slot (`moves_into_container`), does a constructor
  keep it (`allocation_ctor_args`).
- `param::store_away` (with `param::keep`, the label it saturates) derives, from a callee's **body**, whether it parks a
  parameter somewhere that outlives the call, and `retention` reads that
  *before* the declared convention. The reason is the crux of the whole model:
  `own` is the right to release, not a statement about where the value goes. A
  `borrowed` parameter written into a field is retained in fact while declaring
  that it is not. The derivation is two-stage — each body settles what it can
  alone, then the fact saturates along the argument positions bodies forward
  parameters into.
- `param::capture::captured_params` is the one parameter escape/capture walk,
  read by the refcount convention and by the `readonly` / `writeonly` /
  `nocapture` ABI stamp, so an attribute cannot claim what the convention
  denies. `CapturePolicy` names the three positions a consumer may relax (a call
  argument, a re-bind, a `super(…)` receiver), each a proof obligation on the
  consumer that takes it.
- `escape::EscapeKind::of_store` says which store targets place a value where it can
  outlive the frame. Which sub-expressions a control-flow form yields as its value
  is `HirExpr::for_each_value_out`, in `axle_hir`.
- `index_only::IndexOnlyLocals` answers, per local of one body, whether it is
  never re-bound and only ever indexed or measured. The escape stamp that puts a
  frame-confined `new T[k]` buffer in its frame and the release plan that
  withholds its free read this one answer, so a buffer placed in the frame is
  never freed. It errs towards no: any appearance it does not recognise names
  the local.
- `rc` classifies a strong-refcount binding's co-ownership state, so the
  `RefcountInc` and the scope-exit `RefcountDec` come from one verdict. A dec
  without its inc is a premature free, not a leak.
- `reclaim` holds the move predicates shared by the field reclaim and the
  flow-sensitive local one, so a value read as moved by one and live by the
  other cannot be released twice.
- `strings` is the owned-`String` producer predicate — which calls hand back a
  buffer the caller must free.

### `int/` — the window a type allows, and what an operator does to one

The bridge from Axle's integer types and operators to the kernel's `Interval`
domain. `ty_range::int_type_range` says which machine integer a `HirType` is,
hence the window a value of it may occupy; `transfers::arith_binary` /
`bit_binary` give the interval each operator produces, refit through that window
at every step.

The refit is the point, and it is where the conservatism inverts from the rest of
the crate: over-approximating the *maths* is not over-approximating the
*machine*. With `x : i8` in `[0, 127]`, the mathematical interval of `x + 100` is
`[100, 227]` and the register holds `-29`. A bound that excludes the value it
bounds is not a wider bound — it is a licence to elide a guard the value needs.

`const_eval` answers the one integer an expression is known to hold, wrap
included — the value the register holds, never the arithmetic's. It declines the
three shapes where the machine has no value (a division by zero, a shift past
the width, `INT_MIN / -1`). It is a fact rather than a policy: it folds nothing
itself, which is what separates it from sema's `int_eval` below.

`bounded_slots::BoundedSlots` answers, per function, the declared window of every
bounded local and parameter the body never writes and never takes the address of.
It is the one fact about an integer that holds wherever a code-motion pass moves a
read, so it is the only interval a pass may read before `licm`. Recomputed per
function and never persisted; an inverted window, a written or address-taken slot
and an id declared twice each answer `None`, which costs an optimisation and never
a guard.

### `scope.rs` — which locals a name can resolve to

`ScopePoint { source, offset }.visible_locals(function)` answers it from the tree around the declarations: a `let` of a closed block is out, and a `for-of`, C-style `for`, `catch` or `match` binder is in only inside what it scopes. It errs towards admitting a local no binder form claims. It lives here, not as a method on `HirFunction`, because it is a walk — a visitor override in `axle_hir` would enter the call graph codegen is forbidden to read facts from.

### `loops/` — the counted shape of a loop

`counted` is the one recogniser of a counted `for-of`, `while` and C-style `for`
(`CountedShape`: induction, first value, limit, step, and the types a consumer
needs to judge whether it wraps); `cursor` the locals a body steps once per
iteration; `canon` the canonical recurrence of an index over a nest's counters
(`Canonicalizer`). Each answers only for exactly the shape it describes — an
extra write, an `&` or a branch around an increment answers `None`, and the
consumer keeps what it keeps for an unrecognised loop.

---

## The membership rule

A module belongs here when all three hold:

1. it **derives** a fact by walking the HIR;
2. it decides nothing — no stamp, no rewrite, no diagnostic, no HIR built;
3. the fact must have **exactly one answer**, because two derivations that
   disagree are a memory bug rather than a missed optimisation.

What the rule refuses is the useful half:

| Not here | Fails | Where it lives |
|---|---|---|
| A scheduled pass that stamps a field (`may_throw`, `purity`, `alloc_routing`) | (2) | `axle_sema_passes::hir_analyses` |
| The schedule's invalidation domain, its diagnostic sink, its observer | (1) — they name what a rewrite *spoils* and what the driver did, never a property of a program | `axle_sema_passes::pass` |
| An evaluator carrying its own overflow policy (`int_eval`) | (2) — a policy is a decision | `axle_sema_core::int_eval` |
| A verdict a node **carries** (`DivGuard`, `PointerNullability`, …) | (1) — carried, not derived | `axle_hir_core::verdict` |
| A classifier that names a fact but has one reader | (3) — one reader cannot disagree with itself | with its reader |

A crate named for its *relationship* to others — shared, common, utils — admits
anything used twice, and the first module admitted on that basis is the one that
makes the boundary meaningless. This one is named for what it holds, so it can
say no.

## Why a crate and not a module

Rust enforces no order between modules of one crate. As a module, "nothing here
reaches back up into a consumer" is a `//!` that nothing checks: an ordinary
`use` breaks it and compiles, and what it opens is precisely the drift above. As
a crate, cargo refuses the cycle, and `tools/watchdogs/check_layers.sh` pins the
edges that would not be cycles and would still be wrong (`axle_sema`,
`axle_sema_core`, `axle_lexer`, `axle_parser`, `axle_ast`, `axle_codegen`).

## Tests

A fact derived from HIR someone assembled by hand only proves the code agrees
with the author's model of sema, and the models drift — a test that parks a
function's last statement in `stmts` describes a body sema never produces. So a
guard that claims something about a *program* lowers real `.axle` source through
the whole front end (`src/test_support.rs`), which is why `axle_sema` is a
**dev**-dependency here: cargo allows that cycle and `check_layers.sh` ignores
dev-dependencies by design, because a test edge is not a layering edge. A guard
that claims something about a single transfer function keeps its hand-built
input, where the shape is the point.

The `testing` feature exposes constructors that assemble a fact table from raw
rows. Off in a normal build, deliberately — a table built by hand is a *model*
of what sema produces, and the whole point of this crate is that the model and
the program cannot be two different answers.
