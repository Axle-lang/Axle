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
| `trip_count` | how many times a loop runs | `trip_count` on the loop payloads' `HirLoopMeta` | `hir_analyses::loops::trip_count` |
| [entry counts](#a-parameters-count) | what length an array parameter has on entry | `HirFunction::entry_buffer_counts` | `hir_analyses::length::entry_counts` |

| Question | Section |
|---|---|
| Why is a guard still loading the header? | [`len_source`](#len_source--where-an-indexed-access-reads-its-element-count), [`field_len`](#field_len--the-same-completion-one-level-up) |
| Why is a re-bound buffer's count refused? | [the declared count door](#the-declared-count--one-read-door) |
| Why is a loop's weight the default? | [`trip_count`](#trip_count) |

If a proof fails, the access keeps the header load or stays unguarded as `Unknown`
says below, and a loop keeps the default weight.

The two length stamps form one chain, and the order is load-bearing:

```text
lowering          len_source                    field_len          consumers
Array type ─▶ HirLenSource ─▶ (completed from the ─▶ (Const(n) for a  ─▶ codegen GEP and guard,
(Const/Header/     stamp)        declaring local's      field every write  range, bounds_dom,
 Unknown)                        count, through the     fills alike)      precheck
                                 BufferCounts door)
```

## `len_source` — where an indexed access reads its element count

`len_source` has two stages, because the answer has two sources and only one is
visible at lowering.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirIndexExpr`, `HirLValue::Index` | `len_source: HirLenSource` | `Const(n)` / `Header` / `Unknown` |
| a vector `load` / `store` / `storeCompressed` call (`CallEffect`) | `buffer_len: HirLenSource`, not persisted | `Const(n)` / `Unknown` — the lanes are unchecked, so a header answer guards nothing |
| a checked bulk copy (`HirStmtKind::ArrayCopy`) | `dst_len` / `src_len` of `BulkBounds::Checked` | as for an index access: the copy stands for the guards of the loop it replaced |

A vector access that guards each lane keeps the count its rewrite gave it. A gather is seeded by
`hir_passes::idioms::gather_literal`, the other writer of `buffer_len`.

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

A heap buffer allocated with a constant count (`new T[16]`, `T[16](v)`) carries
that count on its **declaring local** (`HirLocal::static_buf_count`), not on its
type.

The pass folds the count into the access when the receiver is a bare `Local`. A
field, index or call receiver has no declaring local and keeps the stamp its type
gave it.

The fold depends on one more question: **does the body re-bind that local?**
`static_buf_count` is written once, from the declaring initialiser, and nothing
invalidates it. So a local re-bound to a different buffer still carries the
first buffer's count.

| The declaring local is… | Stamp | Why |
|---|---|---|
| a `T[N]`, whatever is written to it | `Const(n)` | the length is the type's: it is only ever given another array of `n`, and it has no header |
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
- **Same guard as element access.** `FixedLengths` reads the `BufferCounts` door
  too: a local the body re-binds answers `BufferCount::Rebound` and keeps its
  lowering `Header` stamp, because the count belongs to the first buffer.
- **Premise check.** `run` in
  [`len_source.rs`](/crates/2-sema/axle_sema_passes/src/hir_analyses/length/len_source.rs)
  asserts in debug builds that no frame-resident buffer reads as
  `BufferCount::Rebound`, so a broken premise fails loudly instead of stamping
  the first buffer's size on the second.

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
[`rebound_repeat_buffer_reads_its_header.axle`](/tests/samples/compile_pass/optimize/rebound_repeat_buffer_reads_its_header.axle),
which runs the shape end to end.

### The re-binding scan, and why it is shared

The re-binding question is answered by the shared scan
`HirBlock::binding_writes`, the same one `const_fold` uses before it
propagates an immutable `let` as the constant it means. Both readers fail
identically: a value substituted, or a length assumed, that the running program
does not hold. So the scan lives in one place and rides `HirVisit`, whose descent
covers every part of a body.

*Which* expressions write is not the scan's own list. It reads `ExprWrite`
(`crates/0-base/axle_hir/src/expr/places/writes.rs`), a match that names every variant with no wildcard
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
  `check` is a `Stamped<BoundsCheckPolicy>`, so it also names the system whose
  proof removed the guard (`Lowering` / `AuthorWaived` on a waiver).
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
(`axle_codegen_lowering/src/mem/index/gep.rs`) rather than as positional arguments. Two of its
fields are same-typed enums, so a swap would be silent.

### Why the completion stops at the guard

The count is completed for the surfaces that guard: index reads and targets, unchecked vector
lanes, and checked bulk copies. `arr.length` is completed only where a header load would be unsafe
to leave, on the two shapes above.

| Receiver of `.length` | Stamp after the pass |
|---|---|
| frame-resident `new T[k]`, or an array-literal local, never re-bound | `Const(n)` |
| any other local, a parameter, a field | its lowering stamp |

A guard and a `.length` read want different numbers from the same buffer. The guard wants the
largest index the allocation admits, the read wants the value the program observes. So on one
heap buffer with a literal count, `a[i]` can carry `Const(n)` while `a.length` carries `Header`.

Codegen's `array_len` mirrors this: only `Const(n)` short-circuits, and every other source loads.
`arr.length` on a receiver with no header is already a malformed program, whereas a guard that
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
| every user function body in the program | `len_source` on a field-rooted access, `Header` → `Const(n)` | `Optimise` |

The count it folds is a property of the **class**, not of an instance: a field
whose every assignment in the program allocates the same compile-time count has
that count in every object. So the rule is a scan, not a dataflow.

### The count a constructor parameter supplies

A count that arrives as a **constructor parameter** adds one more premise:
`self.rows = new T[n]` from the constructor `Rows(n)` has no count at the write. The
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

**Premise 1: every write is seen.**

- **How it is held:** a walk of `program.functions`, where a lambda is a function like
  any other, over the program the scan is given: the whole program for a user build, one module for a stdlib build.
- Under a stdlib build only a `Private` field is keyed, since a `pub` one can be
  written from a module the scan never sees.
- **What breaks it:** a stdlib class with a `pub` array field, excluded by
  `candidates` and not scanned.

**Premise 2: every write's count is the same constant.**

- **How it is held:** only a plain `self.f = <allocation>` is read for a count,
  from `new T[N]`, `T[N](v)` or a heap array literal, written directly or through
  a local the body never re-binds (`let table : T[] = [..]; self.f = table;`).
- A count may fold a `const` global, a value-preserving cast, and a computed node
  whose value the interval domain resolves to a point.
- For a write in the class's own constructor, a **constructor parameter** whose
  every construction site passes one agreed constant also counts, and only when
  the class declares one constructor.
- **What breaks it:**
  - an `op=`, `++`, a struct literal or any future `HirLValue` variant, which all
    reach the scan's `visit_lvalue` and disqualify;
  - `&self.f`, which opens a store channel the scan cannot follow;
  - two writes that disagree;
  - a count that is not compile-time;
  - a construction site that passes a non-constant or disagrees.

**Premise 3: the field key names one field.**

- **How it is held:** `HirFieldExpr::origin` is the receiver's *static* type, so a
  class with a base, a class that is anyone's base, a generic template or
  instantiation, a stdlib-synthesised class, and a class **owning a native
  function** are excluded outright.
- **What breaks it:** not applicable: excluded classes are never keyed.

The native exclusion is keyed on the property (a function whose `kind.class()` is
this class and whose body is not in the HIR), not on the class's `methods` list.
A constructor, a destructor and a method all answer the same `kind.class()`.

### A count is a value, not only a name

Real capacities are products (`new i32[BLOCK_VALUES * BATCH_LANES]`,
`new i32[2 * TABLE_SPAN]`). Reading only a literal and a named constant would
leave most tables stamped `Header`.

- `count.rs` folds `+`, `-`, `*`, `/`, `%` and the bit operators through
  [`axle_sema_facts::int::const_eval::const_int`](/crates/2-sema/axle_sema_facts/src/int/const_eval.rs),
  the one compile-time evaluator of an integer expression. It answers only when
  the expression names exactly one value.
- Evaluating the arithmetic here would re-open the question of what `*` does at the
  type's edge. `+ - * <<` wrap, and `INT_MIN / -1` overflows, so a local evaluator
  would get it wrong in the direction that un-guards.
- A count the evaluator cannot reduce to one value is refused, for the same reason a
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

One module per premise, under `crates/2-sema/axle_sema_passes/src/hir_analyses/length/field_len/`:

| Module | Responsibility |
|---|---|
| `candidates.rs` | which fields may be keyed at all |
| `constructors.rs` | the construction-site facts that pin a constructor parameter's value |
| `scan.rs` | the whole-program write walk and the `Unseen` / `Const` / `Disqualified` lattice, one scan per body so a body's locals are never read against another's |
| `local_count.rs` | the count of the buffer a field is assigned from a local, read through `BufferCounts` so a re-bound local answers nothing |
| `count.rs` | the element count an allocation writes into its header, from the write or from the constructor parameters |
| `stamp.rs` | the rewrite |
| `mod.rs` | the `FieldKey` and `run` |

The walk over a body's `let`s is shared with `len_source` (`length/declarations.rs`):
each analysis passes the rule that reads a count off a declaration, so what counts
as a declared count is stated in the analysis that needs it and the walk once.

### Guards

- The disqualifiers have unit tests in `field_len/tests.rs`. They cover the
  constructor-parameter cases: one agreed constant across sites folds, while a
  disagreeing pair, a runtime site and a class with a second constructor keep
  `Header`, and a method parameter is never read through the constructor's sites.
- Three samples whose *exit code* shows a guard survived:
  [`field_len_disagreeing_capacities_still_traps.axle`](/tests/samples/compile_pass/bounds/field_len_disagreeing_capacities_still_traps.axle),
  [`field_len_runtime_capacity_still_traps.axle`](/tests/samples/compile_pass/bounds/field_len_runtime_capacity_still_traps.axle)
  and
  [`field_len_inherited_field_still_traps.axle`](/tests/samples/compile_pass/bounds/field_len_inherited_field_still_traps.axle).
  The last pins the `origin` premise. Drop the inheritance exclusion and a subclass's
  re-allocation is invisible to the base's key. The stale count stands, and the
  out-of-bounds write runs with no trap.
- An IR-text group (`crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`)
  asserts both that the header load disappears and that the guards collapse. Its
  control is sized by a genuinely runtime constructor argument, so the runtime
  control keeps its header loads.

## The declared count — one read door

`HirLocal::static_buf_count` is stamped by `hir_builder::stmt::var_decl` from the
**declaring initialiser** (`T[N]`, `T[N](v)` or `new T[N]` with a constant `N`),
and nothing rewrites it. It names the first buffer the local held:

```text
let a : i32[] = new i32[64];   // static_buf_count = Some(64)
a = new i32[4];                // still Some(64): the count is now too large
```

A count that is too large un-guards whatever trusts it past the end. So the field
is never read raw. Every reader goes through
`axle_sema_facts::place::counts::BufferCounts`, which reads the declared counts
against the body's writes and answers per local:

| `BufferCount` | When | What a reader does with it |
|---|---|---|
| `Trusted(n)` | the body never re-binds the local, or the local is a `T[N]` | uses `n` as the buffer's length |
| `Rebound` | the body re-binds it to a buffer that may have another length | treats the length as unknown at compile time |
| no answer | no declaration gave the local a count | keeps what it had |

The readers:

| Reader | Reads | Does with `Rebound` |
|---|---|---|
| `len_source` | `BufferCounts::of_function_with` (see below) | downgrades the access to `Header`, never `Unknown`, because the buffer still has a header |
| `hir_passes::loops::auto_vectorize` | `BufferCounts::of_function` | keeps the bounds precheck the vector lanes owe |
| `hir_passes::idioms::array_idioms` | `BufferCounts::trusted`, the `Trusted` map | settles no fill, copy or same-array move on the count |
| `hir_analyses::length::entry_counts` | `BufferCounts::of_function_with` over each caller | grants nothing for that argument |
| `hir_analyses::length::field_len` (`local_count.rs`) | `BufferCounts::with_declarations` | reads no count from the local |

`len_source` and `entry_counts` add to the field the frame-resident and array-literal counts
they read off the declarations.

### A parameter's count

`BufferCounts::of_function` adds the count every caller passes for an array parameter
(`HirFunction::entry_buffer_counts`, written by `entry_buffer_counts`, below). The door
answers it through `receiver_count` for a `Local` or a `Param` read alike, with
the same two answers and the same refusal: the count is the argument at entry, so
a body that re-binds the parameter or takes its address answers `Rebound`.

| Reader | Does with a granted `Param` receiver |
|---|---|
| `len_source` | stamps `Const(n)`, as for a local with a declaring count; a `Rebound` parameter keeps the `Header` its type gave it |
| `hir_passes::loops::auto_vectorize` | a literal span inside the count owes no precheck |

#### `entry_buffer_counts`

Runs before `len_source`. For a free function whose every call is listed
(`EnumeratedCalls::complete`) and that takes a dynamic array parameter, it grants
the count when **every call site names the same one**: an argument that is a
local with a known count (`BufferCounts` over the caller, so a `new T[8]` or a
literal), or a parameter of the caller that holds a grant itself. The grants
flow down a chain of calls by a fixpoint that stops when a round grants nothing
new; grants only grow, so it ends.

| Site | Answer |
|---|---|
| every site passes the same count | the parameter reads `Const(n)` through the door above |
| sites disagree | no grant, the `Header` read stays |
| an argument the pass cannot name (a call result, a field) | no grant |

A callee that copies the parameter into a local and re-binds that local reads
the local's own count, never the parameter's grant. Refusing costs a header
load; granting a wrong count removes a guard in front of an out-of-bounds read,
which is why one disagreeing or unnamed site refuses the whole function.

The door answers the same at every point of the pipeline. A transform running
before every analysis and an analysis running after it read one answer, and no
pass has to repair the field first.

The scan is `HirBlock::binding_writes`, the one `len_source` and
`const_fold` use. Its `write` classification is exhaustive, so a new place kind
breaks the build rather than reading as "not a write". Refusing a count that was
in fact stable costs a compile-time length; trusting a stale one un-guards a real
overrun.

## `trip_count`

Bounds how many times a loop runs, so the back-edge `!prof` weight follows a proven
fact instead of a fixed guess.

| Writer of `trip_count` | What it writes |
|---|---|
| `hir_analyses::loops::trip_count` | the four shapes below |
| `hir_analyses::bounds::range` (`counter.rs`) | a tighter bound on a `for-of`, from the intervals |
| `hir_analyses::loops::short_trip` | the bound of a counting `while` the guard intervals prove, short enough to matter or not |

| Stamps onto | Field | Variants |
|---|---|---|
| `HirLoopMeta` (all four loop payloads) | `trip_count: HirTripCount` | `Unknown` / `AtMost(NonZeroU32)` |

Four shapes are proven, one for each kind of induction.

### Additive — a literal span

`for x of lo..hi` or `lo..=hi`, with two integer-literal bounds. The iteration
count is the span itself, so the weight derived from it is exact too.

- The span arithmetic is not this pass's own. It reads `axle_hir::query::trip_count::const_trip_count`
  (`crates/0-base/axle_hir/src/query/flow/trip_count.rs`), the single spelling shared
  with the auto-vectoriser's profitability and empty-tail tests. The two cannot
  disagree about which loops are short.
- An empty or reversed range (`5..0`) stamps `AtMost(1)`: the header is still
  visited once and leaves by the exit edge.

### Bounded — a bound read from a bounded slot

The same range where a bound is a read of a bounded slot: `for x of 0..d` with
`d : i32<0..9>`. The slot's declared window gives a ceiling, never a count, so
the stamp is an upper bound and an empty range clamps to one header visit. Only
the window is read, never a flow fact, so the answer holds wherever a transform
moves the loop.

### Additive counter — a `while` stepped by a literal

```axle
var guard : i32 = 0;
while (guard < 6000) {
    guard = guard + 1;
    if (a[i] == target) { break; }
    i = i + 1;
}
```

`while (c < LIMIT)` or `while (c <= LIMIT)` with a literal limit, where `c` is a local
of the same block set to a literal before the loop. The body is entered at most
`ceil((LIMIT - start) / step)` times for `<` and `ceil((LIMIT - start + 1) / step)` for
`<=`, and the bound is an *upper* bound: a `break`, `return` or `throw` only shortens
the loop. The reasoning lives in `hir_analyses/loops/trip_count/additive_while.rs`; the
step and write recognisers are `axle_sema_facts::loops::counted`'s.

Every condition can only be missed, never relaxed:

- the declaration is in the loop's own block, nothing writes `c` between it and the loop,
  and the function never takes `c`'s address;
- exactly one top-level statement of the body steps `c`, by a positive literal, and
  nothing else in the body or the test writes it, so a conditional step, a second step
  or a reset all leave the loop `Unknown`;
- the body has no `continue`, which would skip the step and let `c` stand still;
- the value after the last step stays inside `c`'s type, so the count cannot wrap below
  the limit, and the comparison is made in `c`'s own width.

The decision journal files the verdict as `additive while`.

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
runtime bound, and any `while` whose growth, step or start is unproven. A counting
`while` bounded only by an *interval* (a parameter seeded by its call sites) is not
a proof of this pass: `trip_count` runs before the intervals exist, so the
interval case is `hir_analyses::loops::short_trip`'s, which also refines the unroll
directive (see [`loops-and-calls.md`](loops-and-calls.md)). `Unknown` is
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
  (`axle_codegen_lowering/src/loops/builder.rs`) and `RangeLoopPlan::trip_count`
  (`axle_codegen_lowering/src/loops/range/plan.rs`). The literal bounds are in scope at the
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
| Constructor-parameter counts under a stdlib build | withheld by design: a stdlib class can be built from another module, so no module-scoped walk sees every site | a whole-program construction-site enumeration at user-build time, which `constructors::collect` runs for user programs |
| `field_len` on a `SafeField` receiver (`obj?.f[i]`) | not stamped: the null-guarded lowering is a different shape | `hir_analyses::length::field_len::stamp`, given its own field proof |
| `trip_count` on `do-while`, C-style `for`, `for-of` over a runtime bound | `Unknown` by design: nothing in those shapes bounds the exit test | a prover per shape in `hir_analyses::loops::trip_count` |
| `mul_induction` bound | loose by design: an upper bound, saturated at the unclassified default | an exact per-iteration model of the induction |
