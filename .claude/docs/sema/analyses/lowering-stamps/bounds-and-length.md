# Bounds checking and array lengths

**What.** Four stamps decide what an indexed access compares its index against,
and how many times a loop runs.

**Why.** An unguarded out-of-bounds access is silent memory corruption. A guard
that compares against a *stale* length is worse than no guard: it lets an
overrun through with a trap that looks correct. The four stamps therefore keep
one answer per buffer, and every consumer reads that answer instead of
re-deriving a length from the type.

**How.** Each stamp answers one question, written by one pass, read by the
consumers listed below.

| Stamp | Question it answers | Field it owns | Writer pass |
|---|---|---|---|
| `len_source` | where an indexed access reads its element count | `len_source` on `HirIndexExpr` and `HirLValue::Index` | `hir_analyses::length::len_source` (completing the lowering stamp) |
| `field_len` | the same, for a receiver rooted at a **field** | the same field, on accesses `len_source` left at `Header` | `hir_analyses::length::field_len` |
| `buf_count` | which `HirLocal::static_buf_count` is still true | `HirLocal::static_buf_count` | `hir_analyses::length::buf_count` (repairs it) |
| `trip_count` | how many times a loop runs | `trip_count` on the loop payloads' `HirLoopMeta` | `hir_analyses::loops::trip_count` |

The three length stamps form one chain, and the order is load-bearing:

```text
lowering          len_source           buf_count            field_len          consumers
Array type ─▶ HirLenSource ─▶ (completed from the  ─▶ (drops a stale  ─▶ (Const(n) for a  ─▶ codegen GEP and guard,
(Const/Header/     stamp)        declaring local's       count on a          field every write  range, bounds_dom,
 Unknown)                        static_buf_count)       re-bound local)     fills alike)      precheck
```

## `len_source` — where an indexed access reads its element count

Two stages, because the answer has two sources and only one of them is visible
at lowering.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirIndexExpr`, `HirLValue::Index` | `len_source: HirLenSource` | `Const(n)` / `Header` / `Unknown` |
| a vector `load` / `store` / `storeCompressed` call (`CallEffect`) | `buffer_len: HirLenSource`, not persisted | `Const(n)` / `Unknown` — the lanes are unchecked, so a header answer guards nothing |

### Stage 1 — lowering

`bounds::check_index_access` writes the stamp, through the one classifier
`hir_builder::bounds::len_source_of`. That classifier is shared with the
`arr.length` read, so a guard and a `.length` read of one buffer cannot pick
different lengths.

| Receiver type | Stamp |
|---|---|
| `Array { Static(n) }` | `Const(n)` |
| `Array { Dynamic }` | `Header` |
| anything else | `Unknown` |

A pointer wrapper is deliberately not peeled. `HeapOwned(elem)` is a pointer to
one element, and answering `Header` for it would read eight bytes below an
allocation that never had a header.

### Stage 2 — the `len_source` analysis

A heap buffer allocated with a constant count (`new T[16]`, `T[16](v)`)
carries that count on its **declaring local** (`HirLocal::static_buf_count`),
not on its type. The pass folds the count into the access when the receiver is
a bare `Local`. A field, index or call receiver has no declaring local to
consult and keeps the stamp its type gave it.

The fold depends on one more question: **does the body re-bind that local?**
`static_buf_count` is written once, from the declaring initialiser, and nothing
invalidates it. So a local re-bound to a different buffer still carries the
first buffer's count.

| The declaring local is… | Stamp | Why |
|---|---|---|
| single-assignment | `Const(n)` | the count is this buffer's length, and it **wins over `Header`**: both describe the same buffer, and a compile-time length lets LLVM's SCEV drop the guard where a loaded one cannot |
| re-bound anywhere in the body | `Header` | the count belongs to the *first* buffer; only the header load tells the truth about the one the local holds |

Trusting the count on a re-bound local is not conservative in the direction it
looks. A re-binding may *shrink* the buffer, which makes the count **larger**
than the real length: the one direction that un-guards an overrun.

### Frame-resident buffers

A `new T[k]` whose allocation the frame holds (`HirNewArray::lives_in_frame`)
is never re-bound, so `.length` on it is stamped `Const(k)`:

- **Why not a header load.** A load of a slot shared by every iteration of an
  enclosing loop may be hoisted above the store that writes it.
- **Same guard as element access.** `FixedLengths` reads the `rebound` set too: a
  local the body writes keeps its lowering `Header` stamp, because the count
  belongs to the first buffer.
- **Premise check.** `run` in
  [`len_source.rs`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/length/len_source.rs)
  asserts in debug builds that the frame count table and the re-bound set are
  disjoint, so a broken premise fails loudly instead of stamping the first
  buffer's size on the second.

### Array literals

A local declared by an array literal (`let a = [1, 2, 3, 4]`) holds that many
elements while it names the first buffer. No builtin changes an array's length
in place, so the premise is the one a declaring count rests on: only a
re-binding, or an address taken, can hand the local another buffer.

| The literal's local is… | Element access and `.length` |
|---|---|
| single-assignment | `Const(n)`, `n` the element count |
| re-bound or address-taken | `Header`, as any re-bound local |

A spread (`[...a, 1]`) is an `ArrayConcat`, not a literal: its length is known
only at run time and it fixes no count. The count is collected in `len_source`
itself (`DeclaredCounts`), not stamped on `HirLocal::static_buf_count`, which the
tier and slot passes read for another question.

### Why the downgrade stops at `Header`

The downgrade stops at `Header` and not at `Unknown` on purpose:

- dropping the count without a header in its place would leave the access with
  **no length at all**, and an access that emits no guard is worse than one
  guarded against a stale bound;
- a `new T[n]` buffer always carries its `[capacity | length]` header, and
  its receiver types as `T[]`, so `Header` is the stamp that buffer truly has.

The true runtime length is always obtainable, paid for with a load.

`Header` is a claim the pass cannot check for itself: it sees a `LocalId` and a
count, not an allocation tier. The claim holds because of two rules in other
passes:

- `static_buf_count` is stamped for `new T[N]` (always header-carrying) and
  `T[N](v)`;
- an `ArrayRepeat` initialising a **dynamic `T[]` slot** is marked `headered`,
  which `alloc_routing::strategy::decide_array_repeat` routes to the libc heap
  and never to `StackAlloca`. A slot that can be re-bound is dynamic, so every
  local downgraded here is header-carrying.

If the stack tier became reachable for a re-bindable repeat, the stamp would stay
`Header` and codegen would read eight bytes below an alloca, a frame slot, as the
element count. The mechanical guards are
`test_decide_array_repeat_headered_forces_libc_malloc_not_stack` and the sample
[`rebound_repeat_buffer_reads_its_header.axle`](../../../../../tests/samples/compile_pass/optimize/rebound_repeat_buffer_reads_its_header.axle),
which runs the shape end to end.

### The re-binding scan, and why it is shared

The re-binding question is answered by the shared scan
`axle_hir::collect_binding_writes`, the same one `const_fold` uses before it
propagates an immutable `let` as the constant it means. Both readers fail
identically: a value substituted, or a length assumed, that the running program
does not hold. So the scan lives in one place and rides `HirVisit`, whose descent
covers every part of a body.

*Which* expressions write is not the scan's own list. It reads `ExprWrite`
(`axle_hir::expr::writes`), a match that names every variant with no wildcard
arm. Adding an expression kind that carries a place stops the build until the
match classifies it. A per-caller `_ => None` would read as "writes nothing" and
be believed. The relational engine's kill sets
(`hir_analyses::bounds::relational::graph::extract::collect_writes`) read the
same answer.

Apart from that downgrade, the stamp only moves towards a constant. An un-run
pass therefore costs precision, never a guard.

### What codegen then does *not* do

Codegen derives no length of its own. A guard in `compute_index_gep` takes its
length from the stamp, not from the receiver type, so the decision cannot drift
between the guard and the GEP shape. Codegen reads one enum:

```rust
match len_source {
    Const(n) => trap against the constant,
    Header   => trap against the `[capacity | length]` load,
    Unknown  => no length is known; emit no guard,
}
```

`Unknown` is conservative in the only direction available: an access whose
length codegen cannot obtain is emitted unguarded, and sema stamps `Checked` on
it only as a default.

- A synthesised access (an owning-array init store) carries `Unknown`, because no
  receiver match decided anything for it.
- An `unsafe` `getUnchecked` is stamped `Unknown` at lowering. It runs
  `check_index_access` for the diagnostics alone, and its guard consults no
  length. The analysis then completes it from the declaring initialiser like every
  other access. The field is therefore *not* a marker for "unchecked": `check` is,
  and `bounds_dom` reads `check` to decide that an elided access dominates nothing.
- The reclaim-slot rewrite (`hir_builder::stdlib_class::instantiate::element_reclaim`)
  carries the original store's `check`, `idx_signedness` and `len_source`, so the
  `ReclaimSlot` reads the identical slot the store wrote.

The same field rides `HirArrayLen` (`arr.length`) and `HirBoundsPrecheck` (the
hoisted once-per-loop check). A precheck copies the stamp of the access it covers.
On the precheck an unstamped source is a **typed internal error**, not a
fallback: `loop_bounds_hoist` and `auto_vectorize` only hoist accesses whose
length they could read. The tempting fallback, loading the header anyway, reads a
header off a buffer that carries none (`index 13 out of bounds for length 0`).

The access facts travel to codegen as one `IndexAccess` spec
(`hir_codegen/mem/index/gep.rs`) rather than as positional arguments. Two of its
fields are same-typed enums, so a swap would be silent.

### Why the completion stops at the guard

The pass writes the two index surfaces and nothing else. `HirArrayLen` keeps its
lowering-time stamp, and no declaring local's count is folded into `arr.length`.
A guard and a `.length` read want different numbers from the same buffer. The
guard wants the largest index the allocation admits. The read wants the value the
program observes.

So on one buffer with a literal count, `a[i]` can carry `Const(n)` while `a.length`
carries `Header`. They are two different lengths, not an oversight. Folding the
second to match the first would widen what `.length` promises. Codegen's
`array_len` mirrors the asymmetry: only `Const(n)` short-circuits, and every other
source loads. Reading a length is not the same risk as trusting one. `arr.length`
on a receiver with no header is already a malformed program, whereas a guard that
reads the wrong length silently admits an out-of-bounds access.

### Guards

- The stamp's own unit tests cover static, dynamic and non-array receivers at
  lowering. In the completion pass they cover precedence over `Header`, a non-local
  receiver, the write path, the re-bound downgrade to `Header`, and the negative
  case where re-binding a *different* local leaves this one at `Const`.
- An IR-diff comparison over the corpus is the guard for any change that moves
  this decision from one place to another. A move must decide the same thing, or it
  is a behaviour change.
- The stamp is not a gate for `loop_bounds_hoist`. The relational engine records
  the sweep that settles why ([`../relational/limits.md`](../relational/limits.md)).

## `field_len` — the same completion, one level up

`len_source` reaches a receiver rooted at a **local**, because a local carries its
declaring count. A receiver rooted at a **field**, such as `self.rows[i]`, has no
declaring binding. It reaches codegen stamped `Header`, so every guard pays a
header GEP and a load, and every elision pass that needs a number to compare
against declines with `NoRecognisedLengthAccessor`.

| Reads | Writes | Tier |
|---|---|---|
| every user function body in the program, and every lambda body | `len_source` on a field-rooted access, `Header` → `Const(n)` | `Optimise` |

The count it folds is a property of the **class**, not of an instance. A field
whose every assignment in the whole program allocates the same compile-time count
has that count in every object that will ever exist. So no reasoning about which
object a receiver denotes is needed. That is what makes the rule a scan rather
than a dataflow.

### The count a constructor parameter supplies

A count that arrives as a **constructor parameter** adds one more premise:
`self.rows = new T[n]` from `constructor(n)` has no count at the write. The
value lives at the *construction sites*. So the count is a property of the class
only when **every** site passes the same compile-time constant.

- `constructors.rs` collects every construction of the class (each `HeapAlloc`,
  `SharedAlloc`, `ArenaAlloc` and `StackAlloc` node, whose `args` are the written
  arguments with no `self`). It requires one agreed constant for each parameter the
  count reads.
- The direction is the same as elsewhere on this page, and stronger. The failure
  is now a **missed site**, not a missed write. A site left out of the enumeration,
  or one passing a non-constant, would leave a smaller real buffer under the
  constructor's larger number, the one direction that un-guards an overrun. One
  site passing a runtime value disqualifies the field whole.
- A construction form the walk does not name is a missing site, so every
  allocation variant that produces an instance is enumerated.
- The count is resolved only for a write **inside that class's own constructor**.
  A `ParamId` is per-function. A method's parameter 1 and its constructor's
  parameter 1 are different bindings with one number, so reading the constructor's
  sites for a method's write would fold a runtime buffer to the constructor's
  constant.
- A class with **two** constructors is not keyed. A construction site names no
  constructor (it holds a `CtorDisposition`, not an id), so the sites cannot be
  attributed to one of them. One constructor per class is held structurally by
  `constructors::collect`, not by the language.
- A class whose construction a `native` body or another stdlib module could perform
  is dropped by `candidates` before any field is keyed.
- Under a **stdlib build** the parameter fold is withheld. A stdlib class can be
  constructed from another module with a different argument, and no module-scoped
  walk enumerates that site. The locally-computed counts stay available.

### What qualifies a field

Three premises, each with a fail-closed disqualifier.

| Premise | How it is held | What breaks it |
|---|---|---|
| every write is seen | a walk of `program.functions` **and** `program.lambdas` (an expression names a lambda body only by its id), over the program the scan is given: the whole program for a user build, one module for a stdlib build. Under a stdlib build only a `Private` field is keyed, since a `pub` one can be written from a module the scan never sees | a stdlib class with a `pub` array field, excluded by `candidates` and not scanned |
| every write's count is the same constant | only a plain `self.f = <allocation>` is read for a count, from `new T[N]`, `T[N](v)` or a heap array literal. A count may fold a `const` global, a value-preserving cast, and a computed node whose value the interval domain resolves to a point. For a write in the class's own constructor, a **constructor parameter** whose every construction site passes one agreed constant also counts, and only when the class declares one constructor | an `op=`, `++`, a struct literal or any future `HirLValue` variant, which all reach the scan's `visit_lvalue` and disqualify; `&self.f`, which opens a store channel the scan cannot follow; two writes that disagree; a count that is not compile-time; a construction site that passes a non-constant or disagrees |
| the field key names one field | `HirFieldExpr::origin` is the receiver's *static* type, so a class with a base, a class that is anyone's base, a generic template or instantiation, a stdlib-synthesised class, and a class **owning a native function** are excluded outright | not applicable: excluded classes are never keyed |

The native exclusion is keyed on the property (a function whose `kind.class()` is
this class and whose body is not in the HIR), not on the class's `methods` list.
A constructor, a destructor and a method all answer the same `kind.class()`.

### A count is a value, not only a name

Real capacities are products (`new i32[BLOCK_VALUES * BATCH_LANES]`,
`new i32[2 * TABLE_SPAN]`). Reading only a literal and a named constant would
leave most tables stamped `Header`.

- `count.rs` folds `+`, `-`, `*`, `/`, `%` and the bit operators through
  [`axle_hir_facts::int::transfers`](../../../../../crates/2-sema/axle_hir_facts/src/int/transfers.rs),
  the same operator-to-interval table every other range consumer reads. It accepts
  the result only when the interval is a single point.
- Evaluating the arithmetic here would re-open the question of what `*` does at the
  type's edge. `+ - * <<` wrap, and `INT_MIN / -1` overflows, so a local evaluator
  would get it wrong in the direction that un-guards.
- A count that the transfer answers as a *range* is refused, for the same reason a
  narrowing cast is refused: the allocation is the runtime value, and a
  merely-bounded count names a buffer the allocation never had.
- Lowering strength-reduces `2 * N` to `N << 1`, so the shift arm is required:
  without it the symbol-table shape does not fold at all.

### Direction of conservatism

A missed write leaves a *stale, larger* count, which un-guards an overrun. That is
why an unrecognised shape disqualifies the field rather than being skipped. "No
count found here" and "no write here" are different statements, and only the
second is safe to ignore. Nothing here widens an existing stamp: only `Header` is
rewritten, and only to `Const`.

### What it buys

The guard becomes `icmp uge idx, n` with no memory in it. The GEP becomes the typed
`[n x T]` shape. A constant-length predicate names no base, so
[`bounds_dom`](../value-range/bounds-dom.md) can let one guard cover every
same-length buffer beside it. That is the struct-of-arrays shape: one index, a row
of same-capacity buffers, many stores in a line, one guard.

### Where it lives

One module per premise, under `crates/2-sema/axle_sema/src/hir_analyses/length/field_len/`:

| Module | Responsibility |
|---|---|
| `candidates.rs` | which fields may be keyed at all |
| `constructors.rs` | the construction-site facts that pin a constructor parameter's value |
| `scan.rs` | the whole-program write walk and the `Unseen` / `Const` / `Disqualified` lattice |
| `count.rs` | the element count an allocation writes into its header, from the write or from the constructor parameters |
| `stamp.rs` | the rewrite |
| `mod.rs` | the `FieldKey` and `run` |

### Guards

- The disqualifiers have unit tests in `field_len/tests.rs`. They cover the
  constructor-parameter cases: one agreed constant across sites folds, while a
  disagreeing pair, a runtime site and a class with a second constructor keep
  `Header`, and a method parameter is never read through the constructor's sites.
- Three samples whose *exit code* shows a guard survived:
  [`field_len_disagreeing_capacities_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_disagreeing_capacities_still_traps.axle),
  [`field_len_runtime_capacity_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_runtime_capacity_still_traps.axle)
  and
  [`field_len_inherited_field_still_traps.axle`](../../../../../tests/samples/compile_pass/bounds/field_len_inherited_field_still_traps.axle).
  The last pins the `origin` premise. Drop the inheritance exclusion and a subclass's
  re-allocation is invisible to the base's key. The stale count stands, and the
  out-of-bounds write runs with no trap.
- An IR-text group (`crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`)
  asserts both that the header load disappears and that the guards collapse. Its
  control is sized by a genuinely runtime constructor argument, so the runtime
  control keeps its header loads.

## `buf_count` — the same repair, for the readers that have no `Header` to fall back on

`len_source` answers the re-binding question for itself, in the one place it can
express the answer: it downgrades the node to `Header`. Three other readers consult
`HirLocal::static_buf_count` **directly**, and none has that escape hatch.
`buf_count` therefore repairs the field itself.

| Repairs | Field | Effect |
|---|---|---|
| `HirLocal` | `static_buf_count: Option<u64>` | cleared on every local its function writes |

The consumers and what a stale count does to each:

| Consumer | Reads the count as | Stale-count failure |
|---|---|---|
| `len_source` | the node's `HirLenSource` | guards the access against the first buffer's size |
| `range` (the interval analysis) | the receiver's length, to prove `0 ≤ i < N` | proves an index in range that is not |
| `bounds_dom` | the length a dominating guard covers | treats a guard as covering indices it does not |
| a vector `load` / `store`'s `CallEffect::buffer_len`, stamped by `len_source` and read by codegen `vector_builtins/memory.rs` | the `N` of the typed `[N x elem]` GEP | an `inbounds` GEP past the end, which is UB rather than a trap |

All four fail the same way, in the same direction. `static_buf_count` is stamped by
`hir_builder::stmt::var_decl` from the **declaring initialiser** (`T[N]`, `T[N](v)`
or `new T[N]` with a constant `N`). Nothing else writes it, and nothing
invalidates it:

```text
let a : i32[] = new i32[64];   // static_buf_count = Some(64)
a = new i32[4];                // still Some(64): the count is now too large
```

A count that is too large un-guards every one of the four consumers past the end.

### Why the field and not each gate

A fifth reader would inherit the hazard by default, which is how this one reached
four. Repairing the field once makes the invariant part of the data: **a surviving
`static_buf_count` names a single-assignment binding.**

### The readers that run before the repair

`hir_passes::loops::auto_vectorize` and `hir_passes::idioms::array_idioms` are
transforms. Every transform runs before every analysis, so neither can wait for
this pass. They take the same scan themselves through
`axle_hir_facts::place::counts::trusted_buf_counts`, which projects the field over
the locals that `collect_binding_writes` does not report. They consult it wherever
a range is checked against a constant count.

The absence of these two from the consumer table is deliberate. The repair covers
the readers scheduled after it, and a reader scheduled before must take the scan.
Without the scan, a re-bound local's stale count reads a literal span as covered:

- in `auto_vectorize` the bounds precheck the vector lanes owe is dropped, and the
  lanes write past the smaller buffer where the scalar loop still trapped;
- in `array_idioms` the count is the proof that settles a fill, a copy or a
  same-array move. Each collapses the whole loop into one `@llvm.memset`, `memcpy`
  or `memmove` with no per-iteration guard left in it. A count read as covering a
  span it does not cover is a memory-safety fault, not a missed optimisation. Every
  one of those rewrites also requires a pointer-like receiver, the only shape whose
  count the idiom consults.

### Direction of conservatism

Dropping a count that was in fact stable costs a compile-time length: the access
falls back to the header load it would have used anyway, and the GEP falls back to
the flat `T [i]` shape. Keeping a stale one un-guards a real overrun. So every write
form counts, through the same `axle_hir::collect_binding_writes` scan that
`len_source` and `const_fold` use. Its `write` classification is exhaustive, so a
new place kind breaks the build rather than reading as "not a write".

### Ordering

`buf_count` is scheduled directly after `len_source`. It needs the raw counts in
order to repair them, and `len_source` has to read them before the repair clears a
stale one. It runs before `field_len`, and before the readers `range`, `bounds_dom`
and codegen. The analyses table in `hir_analyses/schedule.rs` gives it no `requires`
edge, so the position is held by the pinned `EXPECTED_ORDER` list in that file's
tests. A schedule edit that drops or reorders this row is a correctness change.

This pass carries no `analyses_run` bit. It is the one stamp on this page whose
absence is not merely a lost optimisation: skipping it restores the stale count and
every consumer with it. What holds it is the pinned order and the pass's own unit
tests.

## `trip_count`

Bounds how many times a loop runs, so the back-edge `!prof` weight follows a proven
fact instead of a fixed guess.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirLoopMeta` (all four loop payloads) | `trip_count: HirTripCount` | `Unknown` / `AtMost(NonZeroU32)` |

Two shapes are proven, one for each kind of induction.

### Additive — a literal span

`for x of lo..hi` or `lo..=hi`, with two integer-literal bounds. The iteration
count is the span itself, so the weight derived from it is exact too.

- The span arithmetic is not this pass's own. It reads `axle_hir::const_trip_count`
  (`crates/0-base/axle_hir/src/query/trip_count.rs`), the single spelling shared
  with the auto-vectoriser's profitability and empty-tail tests. The two cannot
  disagree about which loops are short.
- An empty or reversed range (`5..0`) stamps `AtMost(1)`: the header is still
  visited once and leaves by the exit edge.

### Inclusive step — a literal bound below the type's last value

The same walk stamps `HirLoopMeta::inclusive_step` (`InclusiveStep`:
`MayLeaveCounterType` default / `StaysInCounterType`) on a `for-of`. `InclusiveStep::for_range`
answers `StaysInCounterType` for an inclusive range whose `hi` is an integer literal
strictly below the counter type's `IntKind::max()`; every other bound answers the
default. Codegen's range latch reads it to drop the wrap compare — see
[`../../codegen/lowering/loops.md`](../../../codegen/lowering/loops.md). The field is
serialised, so it rides the stdlib metadata schema (`CURRENT_SCHEMA_VERSION`).

### Multiplicative — a capacity doubling

A `while (cap < need) { cap = cap * 2 }` loop is bounded by how many times the entry
value can be multiplied inside its own integer type. For an `i64` starting at 16,
that is 58 steps. The reasoning lives in `hir_analyses/shared/mul_induction.rs`. The
fact that makes it possible is **positivity**, and it comes from the floor these
loops are written with:

```axle
if (newcap < 16) { newcap = 16; }     // both paths leave newcap >= 16
while (newcap < need) { newcap = newcap * 2; }
```

- The negated test is the whole proof. The fall-through reaches the loop only
  because `newcap >= 16` already holds, so an `else` arm disqualifies the shape.
- A floor of `0` proves nothing. From `0` the multiplication never moves, and the
  loop does not terminate, which would make any bound false rather than loose. A
  positive literal binding is the other accepted proof.
- Two details are load-bearing. `strength_reduce` has already rewritten `cap * 2`
  into `cap << 1` by the time this runs, so the matcher reads shifts too. Lowering
  parks a body's single expression in `result` rather than `stmts`, so the matcher
  reads that slot.

The bound is **loose, not exact**: it is an upper bound, not the one or two
doublings a typical call performs. That is adequate because of the saturation rule
below. The alternative is the unclassified default.

Everything else stays `Unknown`: `do-while`, C-style `for`, a `for-of` over a
runtime bound, and any `while` whose growth or positivity is unproven. A counting
`while` bounded only by an *interval* (a parameter seeded by its call sites) is not
a `trip_count` fact either: `trip_count` runs before the intervals exist, so the
interval case is `hir_analyses::loops::short_trip`'s, which refines the unroll
directive instead (see [`loops-and-calls.md`](loops-and-calls.md)). `Unknown` is
exactly the weight every loop carried before the stamp existed, so a prover that
gives up forfeits a refinement and never misstates one.

### What codegen does with it

- Codegen turns the bound into a ratio in `optimization::metadata::branch_weights`.
  A loop of `n` iterations visits its header `n + 1` times and leaves on the last,
  so a proven bound of `n` weights the back-edge `(n, 1)`.
- A bound at or above the `Unknown` default saturates there. Proving a loop *long*
  never weights it hotter than leaving it unproven. The mechanism is one-directional:
  every loop is weighted either as before, or strictly less hot because a bound was
  proven.
- The attach sites read the stamp through `HirLoopBuilder::with_trip_count`
  (`hir_codegen/loops/mod.rs`) and `RangeLoopPlan::trip_count`
  (`hir_codegen/loops/range/plan.rs`). The literal bounds are in scope at the
  range-loop compare, and codegen still does not derive the count from them
  (CONV-001).

### Ordering

`trip_count` is an analysis row placed **before** `loop_unroll` in the analyses
table, because `loop_unroll` reads the stamp: a provably short loop is not
vectorised or unrolled. It runs after the `auto_vectorize` transform, so it sees the
rewritten vector main loop and its residual tail. It carries no `analyses_run` bit.
The metadata is advisory, so an un-run pass forfeits a refinement and cannot
miscompile, as with `range` and `div_guard`.

The `while` stamp is applied from `visit_block` rather than `visit_stmt`. The
positivity proof lives in the **preceding sibling statement**, which a
per-statement visit cannot see.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index
- [`allocation.md`](allocation.md): allocation tier decisions
- [`../relational.md`](../relational.md): `range` bounds-check elision analysis
- [`../../../codegen/lowering/memory.md`](../../../codegen/lowering/memory.md): codegen consumer for bounds stamps

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Constructor-parameter counts under a stdlib build | withheld by design: a stdlib class can be built from another module, so no module-scoped walk sees every site | a whole-program construction-site enumeration at user-build time, which `constructors::collect` already runs for user programs |
| `field_len` on a `SafeField` receiver (`obj?.f[i]`) | not stamped: the null-guarded lowering is a different shape | `hir_analyses::length::field_len::stamp`, if the null-guarded branch is given its own field proof |
| `trip_count` on `do-while`, C-style `for`, and a `for-of` over a runtime bound | `Unknown` by design: nothing in those shapes bounds the exit test | a prover per shape in `hir_analyses::loops::trip_count` |
| `mul_induction` bound | loose by design, not exact: an upper bound, saturated at the unclassified default | a tighter bound would need an exact per-iteration model of the induction |
