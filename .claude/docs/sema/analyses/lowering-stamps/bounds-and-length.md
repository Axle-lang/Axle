# Bounds checking and array lengths

Four stamps coordinate bounds checking: `len_source` for index guards,
`field_len` for the field-rooted receivers `len_source` cannot reach,
`buf_count` for the local-level repair, and `trip_count` for loop iteration
bounds.

| Stamp | Question it answers | Field it owns |
|---|---|---|
| `len_source` | where an indexed access reads its element count | `len_source` on `HirIndexExpr` and `HirLValue::Index` |
| `field_len` | the same, for a receiver rooted at a **field** | the same field, on the accesses `len_source` left at `Header` |
| `buf_count` | which `HirLocal::static_buf_count` is still true | `HirLocal::static_buf_count` |
| `trip_count` | how many times a loop runs | the four loop payloads' `trip_count` |

## `len_source` — where an indexed access reads its element count

Two-stage, because the answer has two sources and only one of them is visible at
lowering.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirIndexExpr`, `HirLValue::Index` | `len_source: HirLenSource` | `Const(n)` / `Header` / `Unknown` |

### Stage 1 — lowering

`bounds::check_index_access` writes the stamp from the same receiver match that
decides `BoundsCheckPolicy`:

| Receiver type | Stamp |
|---|---|
| `Array { Static(n) }` | `Const(n)` |
| `Array { Dynamic }` | `Header` |
| anything else | `Unknown` |

### Stage 2 — the `len_source` analysis

A heap buffer allocated with a constant count (`malloc<T>(16)`, `T[16](v)`)
carries that count on the **declaring local** (`HirLocal::static_buf_count`), not
on its type. The pass folds it in for a receiver that is a bare `Local` — a
field / index / call receiver has no declaring local to consult and keeps
whatever its type said.

Which way it folds turns on a second question: **does the body re-bind that
local?** `static_buf_count` is written once, from the declaring initialiser, and
nothing invalidates it, so a local re-bound to a different buffer still carries
the first one's count. The two answers are not symmetric.

| The declaring local is… | Stamp | Why |
|---|---|---|
| single-assignment | `Const(n)` | the count is this buffer's length, and it **wins over `Header`** — the two describe the same buffer and the constant is the more precise description, because a compile-time length lets LLVM's SCEV drop the guard where a loaded one cannot |
| re-bound anywhere in the body | `Header` | the count belongs to the *first* buffer; only the header load tells the truth about the one the local holds |

Trusting the count on a re-bound local is not conservative in the direction it
looks. A re-binding may *shrink* the buffer, and the count is then **larger**
than the real length — the one direction that un-guards an overrun.

### Why the downgrade stops at `Header`

The downgrade stopping at `Header` and not at `Unknown` is the point of the
second row above, not a detail of it:

- dropping the count without putting the header in its place would leave the
  access with **no length at all**, and an access that emits no guard is worse
  than one guarded against a stale bound;
- a `malloc<T>(n)` buffer always carries its `[capacity | length]` header, and
  its receiver types as `T[]`, so `Header` is also the lowering stamp the
  downgrade returns it to — never a claim invented here.

The true runtime length is always obtainable, paid for with a load.

`Header` is also a claim the pass cannot check for itself — it sees a `LocalId`
and a count, not an allocation tier. The claim holds because of a rule in another
pass:

- `static_buf_count` is stamped for `malloc<T>(N)` (always header-carrying) and
  `T[N](v)`;
- an `ArrayRepeat` initialising a **dynamic `T[]` slot** is marked `headered`,
  which `strategy::decide_array_repeat` routes to the libc heap and never to
  `StackAlloca`;
- a slot that can be re-bound is dynamic, so every local downgraded here is
  header-carrying.

Nothing here would change if the stack tier became reachable for a re-bindable
repeat: the stamp would stay `Header` and codegen would read eight bytes below an
alloca — a frame slot — as the element count, comparing the index against
whatever it held.
`test_decide_array_repeat_headered_forces_libc_malloc_not_stack` is the
mechanical guard, and `rebound_repeat_buffer_reads_its_header.axle` runs the
shape end to end.

### The re-binding scan, and why it is shared

The re-binding question is answered by the shared
`axle_hir::collect_binding_writes` scan — the same one `const_fold` consults
before propagating an immutable `let` like the constant it means. Both readers
fail identically (a value substituted, or a length assumed, that the running
program does not hold), so the scan lives in one place and rides `HirVisit`,
whose descent cannot silently stop covering part of a body.

*Which* expressions write is not the scan's own list: it reads `ExprWrite`
(`axle_hir::expr::writes`), a match that names every variant with no wildcard
arm. The enumeration sits there — rather than being restated by each consumer —
because the failure it guards against is invisible at the point it happens: a
per-caller `_ => None` reads as "writes nothing" and is believed, so a new
expression kind carrying a place would silently un-guard whatever rested on the
binding. In the shared form, adding that variant stops the build instead. The
relational engine's kill sets (`relational::graph::extract::collect_writes`) ride the
same answer.

Apart from that downgrade the stamp only ever moves towards a constant, so an
un-run pass costs precision, never a guard.

### What codegen then does *not* do

Deriving the guard's length in `compute_index_gep` takes a four-branch if-chain
over `receiver.ty.peel_array()`, `static_array_len()`, a locals-table lookup for
`static_buf_count`, and `is_dynamic_array()` — four shape decisions taken in
codegen, with the precedence between them expressed as nothing more than the
order of the branches (CONV-001). Codegen instead reads one enum:

```rust
match len_source {
    Const(n) => trap against the constant,
    Header   => trap against the `[capacity | length]` load,
    Unknown  => no length is known; emit no guard,
}
```

`Unknown` is conservative in the only direction available: an access whose length
codegen cannot obtain was already emitted unguarded, and sema stamps `Checked`
there only as a default.

- A synthesised access (an owning-array init store) carries `Unknown` because no
  receiver match decided anything for it.
- An `unsafe` `getUnchecked` is stamped `Unknown` at lowering too — it runs
  `check_index_access` for the diagnostics alone, and its guard consults no
  length — but `hir_analyses::len_source` completes it from the declaring
  initialiser like every other access. So the field is *not* a marker for "this
  access is unchecked": `check` is, and `bounds_dom` reads `check` to decide that
  an elided access dominates nothing. The reclaim-slot rewrite in
  `stdlib_class/instantiate/element_reclaim.rs` carries the original's value
  through, like `check` and `idx_signedness` beside it, so the `ReclaimSlot`
  reads the identical slot the store wrote.

The same field rides `HirArrayLen` (`arr.length`) and `HirBoundsPrecheck` (the
hoisted once-per-loop check), written through the one classifier
`bounds::len_source_of`, so a program cannot guard an access against one length
while reading another for the same buffer. On the precheck an unstamped source is
a **typed internal error**, not a fallback: `loop_bounds_hoist` and
`auto_vectorize` are the two passes that build one, and each hoists only accesses
whose length it could read, so a precheck an `Unknown` receiver reaches is one
codegen refuses. The tempting fallback — load the header anyway — is exactly the
crash a previous attempt produced (`index 13 out of bounds for length 0`, a
header read off a buffer that carries none).

The access facts travel to codegen as one `IndexAccess` spec rather than five
positionals, two of which are same-typed enums (CONV-013/014).

### Why the completion stops at the guard

The pass writes the two index surfaces and nothing else: `HirArrayLen` keeps its
lowering-time stamp, and no declaring local's count is folded into `arr.length`.
A guard and a `.length` read want different things from the same number — the
guard wants the largest index the allocation admits, the read wants the value the
program observes. Keeping them apart means a `.length` that is not already
`Const` loads the header (the live value) rather than answering with a
compile-time description of the allocation, so the two can never disagree in a
way that silently truncates a loop over the array.

The shape that makes this look like an oversight, so it is named here: on one
buffer with a literal count, `a[i]` can carry `Const(n)` while `a.length` carries
`Header` — two different precisions for what reads like one length. They are two
different lengths. Folding the second to match the first is a **widening of what
`.length` promises**, not a missing visit, and it costs the property above.
Codegen's `array_len` mirrors the asymmetry: only `Const(n)` short-circuits,
every other source loads. Reading a length is not the same risk as trusting one
— `arr.length` on a receiver carrying no header is already a malformed program,
whereas a guard reading the wrong length silently admits an out-of-bounds access.

### Guards

- The stamp's own unit tests: static / dynamic / non-array at lowering; and in
  the completion pass, precedence over `Header`, a non-local receiver, the write
  path, the re-bound downgrade to `Header`, and the negative case where
  re-binding a *different* local leaves this one at `Const`.
- The codegen switch was additionally checked by a whole-corpus IR diff that came
  back byte-identical — moving a decision must decide the same thing, or it is a
  change wearing a refactor's clothes.
- Note for anyone tempted to reuse this as a *gate*: it cannot widen
  `loop_bounds_hoist`. Measured over the corpus, there is no access where this
  stamp knows a length the receiver type has lost — see
  [`../relational/limits.md`](../relational/limits.md), which records that sweep
  and the other re-attempts it settles.

## `field_len` — the same completion, one level up

`len_source` reaches a receiver rooted at a **local**, because a local carries
its declaring count. A receiver rooted at a **field** — `self.rows[i]`, and on
real programs that is almost all of them — has no declaring binding, so it
arrives at codegen stamped `Header`: every guard pays a header GEP and a load,
and every elision pass that needs a number to compare against declines with
`NoRecognisedLengthAccessor`.

| Reads | Writes | Tier |
|---|---|---|
| every user function body in the program (the scan reads the lambdas' writes; the stamp does not rewrite a lambda's accesses, which keep `Header`) | `len_source` on a field-rooted access, `Header` → `Const(n)` | `Optimise` |

The count it folds is a property of the **class**, not of an instance: a field
whose every assignment in the whole program allocates the same compile-time
count has that count in every object that will ever exist. So no reasoning about
which object a receiver denotes is needed — which is what makes the rule cheap
enough to be a scan rather than a dataflow.

### The count a constructor parameter supplies

A count that arrives as a **constructor parameter** adds one more premise:
`self.rows = malloc<T>(n)` from `constructor(n)` has no count at the write — the
value lives at the *construction sites* — so the count is a property of the class
only when **every** site passes the same compile-time constant.

- `constructors.rs` collects every construction of the class — each `HeapAlloc` /
  `SharedAlloc` / `ArenaAlloc` / `StackAlloc` node, whose `args` are the written
  arguments with no `self` — and requires one agreed constant for each parameter
  the count reads.
- The direction is the same as everywhere else on this page and stronger,
  because the failure is now a **missed site** rather than a missed write: a site
  left out of the enumeration, or a site passing a non-constant, would leave a
  smaller real buffer under the constructor's larger number — the one direction
  that un-guards an overrun. One site that passes a runtime value therefore
  disqualifies the field whole.
- A construction form the walk does not name is a missing site rather than a
  skipped one, which is why every allocation variant that produces an instance is
  enumerated.
- The count is resolved only for a write **inside that class's own
  constructor**: `ParamId` is per-function, so a method's parameter 1 and its
  constructor's parameter 1 are different bindings wearing one number, and
  reading the constructor's sites for a method's write would fold a runtime
  buffer to the constructor's constant.
- A class carrying **two** constructors is not keyed either, and for the same
  reason: a construction site names no constructor — it holds a
  `CtorDisposition`, not an id — so the sites cannot be attributed, and the
  second constructor's `ParamId` would be read through the first one's list. One
  constructor per class is the premise, held structurally by
  `constructors::collect` rather than by the language forbidding a second.
- A class whose construction a `native` body or another stdlib module could
  perform is dropped a level up by `candidates`, before any field is keyed.
- Under a **stdlib build** the parameter fold is withheld outright: a class this
  module defines can be constructed from another module with a different
  argument, and no module-scoped walk can enumerate that site. The
  locally-computed counts stay available there; only the whole-program claim is
  dropped.

### What qualifies a field

Three premises, each with a fail-closed disqualifier.

| Premise | How it is held | What breaks it |
|---|---|---|
| every write is seen | a walk of `program.functions` **and** `program.lambdas` (an expression names a lambda body only by its id) — over the program the scan is given, which is the whole program for a user build and **one module** for a stdlib build; under a stdlib build only a `Private` field is keyed, since a `pub` one can be written from a module the scan never sees | a stdlib class with a `pub` array field — excluded by `candidates`, not scanned |
| every write's count is the same constant | only a plain `self.f = <allocation>` is read for a count, from `malloc<T>(N)` / `T[N](v)` / a heap array literal, folding a `const` global, a value-preserving cast, and a computed node whose value the interval domain resolves to a point — or, for a write in the class's own constructor, a **constructor parameter** whose every construction site passes one agreed constant, and only when the class declares one constructor | an `op=`, an `++`, a struct literal, or any future `HirLValue` variant — all of which reach the scan's `visit_lvalue` and disqualify; `&self.f`, which opens a store channel the scan cannot follow; two writes that disagree; a count that is not compile-time; a construction site that passes a non-constant or disagrees |
| the field key names one field | `HirFieldExpr::origin` is the receiver's *static* type, so a class with a base, a class that is anyone's base, a generic template or instantiation, a stdlib-synthesised class, and a class **owning a native function** are all excluded outright | — |

The native exclusion is keyed on the property — a function whose `kind.class()`
is this class and whose body is not in the HIR — rather than on the class's
`methods` list, which is one spelling of where such a function is registered.
A constructor, a destructor and a method all answer the same `kind.class()`.

### A count is a value, not only a name

Real capacities are products — `malloc<i32>(BLOCK_VALUES * BATCH_LANES)`,
`malloc<i32>(2 * TABLE_SPAN)` — so reading only a literal and a named constant
would leave every table in a corpus stamped `Header`.

- `count.rs` therefore folds `+`, `-`, `*`, `/`, `%` and the bit operators
  through
  [`axle_hir_facts::int::transfers`](../../../../../crates/2-sema/axle_hir_facts/src/int/transfers.rs),
  the same operator-to-interval table every other range consumer already reads,
  and accepts the result only when the interval is a single point.
- The alternative — evaluating the arithmetic here — would re-open the question
  of what `*` does at the type's edge, and get it wrong in the direction that
  un-guards: `+ - * <<` wrap, and `INT_MIN / -1` overflows.
- A count that the transfer answers as a *range* is refused for the same reason a
  narrowing cast is: the allocation is the runtime value, and a merely-bounded
  count names a buffer the allocation never had.
- Lowering strength-reduces `2 * N` to `N << 1`, so the shift arm is not an
  extra: without it the symbol-table shape does not fold at all.

### Direction of conservatism

A missed write leaves a *stale, larger* count and un-guards an overrun. That is
why an unrecognised shape has to disqualify rather than be skipped over: "no
count found here" and "no write here" are different statements, and only the
second is safe to ignore. Nothing here widens an existing stamp — only `Header`
is rewritten, and only to `Const`.

### What it buys

The guard becomes `icmp uge idx, n` with no memory in it, the GEP becomes the
typed `[n x T]` shape, and — the larger effect —
[`bounds_dom`](../value-range/bounds-dom.md) can then let one guard cover every
same-length buffer beside it, because a constant-length predicate names no base.
That is the struct-of-arrays shape: one index, a row of same-capacity buffers,
thirty stores in a line, one guard.

### Where it lives

One module per premise, under
`crates/2-sema/axle_sema/src/hir_analyses/length/field_len/`:

| Module | Responsibility |
|---|---|
| `candidates.rs` | which fields may be keyed at all |
| `constructors.rs` | the construction-site facts that pin a constructor parameter's value |
| `scan.rs` | the whole-program write walk and the `Unseen`/`Const`/`Disqualified` lattice |
| `count.rs` | the element count an allocation writes into its header, from the write itself or from the constructor parameters |
| `stamp.rs` | the rewrite |
| `mod.rs` | the `FieldKey` and `run` |

### Guards

- The disqualifiers have unit tests in `field_len/tests.rs` — including the
  constructor-parameter cases (one agreed constant across sites folds; a
  disagreeing pair, a runtime site and a class with a second constructor keep
  `Header`; and a method parameter is never read through the constructor's
  sites).
- Three samples whose *exit code* proves a guard survived:
  [`field_len_disagreeing_capacities_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_disagreeing_capacities_still_traps.axle),
  [`field_len_runtime_capacity_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_runtime_capacity_still_traps.axle)
  and
  [`field_len_inherited_field_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_inherited_field_still_traps.axle).
  The last is the one that pins the `origin` premise: drop the inheritance
  exclusion and the subclass's re-allocation is invisible to the base's key, the
  stale count stands, and the sample's out-of-bounds write runs with no trap.
- An IR-text group (`field_len_ir.rs`) asserting both that the header load
  disappears and that the guards collapse, against a control sized by a genuinely
  runtime constructor argument — the `const_capacity`, computed-capacity and
  constructor-parameter samples all reaching the folded shape, the runtime
  control keeping its header loads.

## `buf_count` — the same repair, for the readers that have no `Header` to fall back on

`len_source` answers the re-binding question for itself, in the one place it can
express the answer (downgrade the node to `Header`). Three other readers consult
`HirLocal::static_buf_count` **directly**, and none of them has that escape
hatch. `buf_count` therefore repairs the field itself.

| Repairs | Field | Effect |
|---|---|---|
| `HirLocal` | `static_buf_count: Option<u64>` | cleared on every local its function writes |

The four consumers and what a stale count does to each:

| Consumer | Reads the count as | Stale-count failure |
|---|---|---|
| `len_source` | the node's `HirLenSource` | guards the access against the first buffer's size |
| `range` (`range/env.rs`) | the receiver's length, to prove `0 ≤ i < N` | proves an index in range that is not |
| `bounds_dom` | the length a dominating guard covers | treats a guard as covering indices it does not |
| codegen `mem/index/gep.rs` | the `N` of the typed `[N x elem]` GEP | an `inbounds` GEP past the end — UB rather than a trap |

All four fail the same way and in the same direction. `static_buf_count` is
stamped by `hir_builder::stmt::var_decl` from the **declaring initialiser**
(`T[N]` / `T[N](v)` / `malloc<T>(N)` with a constant `N`); nothing else writes it
and nothing invalidates it, so

```text
let a : i32[] = malloc<i32>(64);   // static_buf_count = Some(64)
a = malloc<i32>(4);                // still Some(64)
```

leaves a count *larger* than the real length. Every one of the four then
un-guards an access past the end.

### Why the field and not each gate

A fifth reader would inherit the hazard by default — which is how this one
reached four. Repairing the field once means the invariant is carried by the
data: **a surviving `static_buf_count` names a single-assignment binding.**

### The readers that run before the repair

`hir_passes::auto_vectorize` and `hir_passes::array_idioms` are transforms, and
every transform runs before every analysis, so neither can wait for this pass.
They ask the same question themselves, through
`axle_hir_facts::place::counts::trusted_buf_counts` — the projection of the field
over the locals the same `collect_binding_writes` scan does not report — and
consult it wherever a range is measured against a constant count.

Their absence from the table above is the point of the rule: the repair covers
the readers scheduled after it, and a reader scheduled before must take the scan.
Without it, a re-bound local's stale count reads a literal span as covered:

- in `auto_vectorize` that drops the bounds precheck the vector lanes owe, and
  the lanes write past the smaller buffer where the scalar loop still trapped;
- in `array_idioms` the count is the proof that settles a fill, a copy or a
  same-array move — each of which collapses the whole loop into one
  `@llvm.memset` / `memcpy` / `memmove` with no per-iteration guard left in it —
  so a count read as covering a span it does not cover is a memory-safety fault
  rather than a missed optimisation. Every one of those rewrites also requires a
  pointer-like receiver, which is the only shape whose count the idiom ever
  consults.

### Direction of conservatism

Dropping a count that was in fact stable costs a compile-time length: the access
falls back to the header load it would have used anyway, and the GEP to the flat
`T [i]` shape. Keeping a stale one un-guards a real overrun. So every write form
counts, through the same `axle_hir::collect_binding_writes` scan `len_source` and
`const_fold` use, whose `write` classification is exhaustive — a new place kind
breaks the build rather than reading as "not a write".

### Ordering

Runs immediately **after** `len_source` (`requires = ["len_source"]`), which
needs the raw counts in order to decide `Const` vs `Header` at all, and **before**
the other three consumers — `range` and `bounds_dom` come later in the schedule,
and codegen reads the field last of all. The two passes are adjacent in the
asserted `EXPECTED_ORDER`, so an accidental reorder reddens there rather than in
a miscompile.

This pass carries no `AnalysesRun` bit, and it is the one on this page whose
absence is not merely a lost optimisation: most stamps here default to the
conservative answer, whereas skipping this repair restores the stale count and
every consumer with it. What holds it is the asserted `EXPECTED_ORDER` row and
its own unit tests, not a runtime bit — so a schedule edit that drops it must be
read as a correctness change.

## `trip_count`

Bounds how many times a loop runs, so codegen's back-edge `!prof` weight follows
a proven fact instead of a fixed guess.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirLoopMeta` (all four loop payloads) | `trip_count: HirTripCount` | `Unknown` / `AtMost(NonZeroU32)` |

Two shapes are proven, one per kind of induction.

### Additive — a literal span

`for x of lo..hi` / `lo..=hi` with two integer-literal bounds, whose iteration
count is the span itself: exact, so the weight derived from it is exact too.

- The span arithmetic is not this pass's own: it reads
  `axle_hir::const_trip_count` (`axle_hir/src/query/trip_count.rs`), the single
  spelling shared with the auto-vectoriser's profitability and empty-tail tests,
  so the two cannot disagree about which loops are short.
- An empty or reversed range (`5..0`) stamps `AtMost(1)`: the header is still
  visited once and leaves by the exit edge.

### Multiplicative — a capacity doubling

A `while (cap < need) { cap = cap * 2 }`, bounded by how many times the entry
value can be multiplied inside its own integer type (58 from a floor of 16, in
`i64`). The reasoning lives in `hir_analyses::mul_induction`; the fact that makes
it possible is **positivity**, and it comes from the floor these loops are
written with:

```axle
if (newcap < 16) { newcap = 16; }     // both paths leave newcap >= 16
while (newcap < need) { newcap = newcap * 2; }
```

- The negated test is the whole proof — the fall-through reaches the loop only
  because `newcap >= 16` already — so an `else` arm disqualifies the shape.
- A floor of `0` proves nothing: from `0` the multiplication never moves and the
  loop does not terminate, which would make any bound false rather than loose. A
  positive literal binding is the other accepted proof.
- Two details are load-bearing and both were found by looking at real HIR:
  `strength_reduce` has already rewritten `cap * 2` into `cap << 1` by the time
  this runs, and lowering parks the body's single expression in `result` rather
  than `stmts`.

This bound is **loose, not exact** — 58 against a truth of one or two doublings —
which is adequate because of the saturation rule below: the alternative is 1024.

Everything else stays `Unknown` — `do-while`, C-style `for`, a `for-of` over a
runtime bound, and any `while` whose growth or positivity is unproven. `Unknown`
is exactly the weight every loop carried before the stamp existed, so a prover
that gives up forfeits a refinement and never mis-states one.

### What codegen does with it

- Codegen turns the bound into a ratio in `optimization::metadata::branch_weights`
  — a loop of `n` iterations visits its header `n + 1` times and leaves on the
  last, so a proven bound of `n` weights the back-edge `(n, 1)`.
- A bound at or above the `Unknown` default saturates there, so proving a loop
  *long* never weights it hotter than leaving it unproven. That makes the whole
  mechanism one-directional: every loop is weighted either exactly as before, or
  strictly less hot because a bound was proven.
- The two attach sites read it through `HirLoopBuilder::with_trip_count` and
  `RangeLoopPlan::trip_count` — the literal bounds are in scope at the range-loop
  compare, and codegen still does not read them (CONV-001).

### Ordering

Sits with the other per-loop stamps, immediately after `loop_unroll`, and
therefore after the `auto_vectorize` transform: it sees the rewritten vector main
loop and its residual tail rather than the pre-rewrite loop that neither of them
is. No `AnalysesRun` bit — the metadata is advisory, so an un-run pass forfeits a
refinement and cannot miscompile (like `range` / `div_guard`). The `while` stamp
is applied from `visit_block` rather than `visit_stmt`, because the positivity
proof lives in the **preceding sibling statement**, which a per-statement visit
cannot see.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md) — the master index
- [`allocation.md`](allocation.md) — allocation tier decisions
- [`../relational.md`](../relational.md) — `range` bounds-check elision analysis
- [`../../../codegen/lowering/memory.md`](../../../codegen/lowering/memory.md) — codegen consumer for bounds stamps
