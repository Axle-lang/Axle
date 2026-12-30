# Bounds analysis — `bounds/infer` + `bounds/propagate`

**What.** How the compiler decides, for one `arr[i]`, whether the runtime bounds
guard survives, and if not which tier removed it.

**Why.** A guard is dropped only on a proof, so every tier answers with a
verdict that says who proved it.

**How to read it.** The elision pipeline is the map and the tier table names each
proof. The hoist is the only part that **emits** a check, so read its premises
before trusting it.

`hir_builder/bounds/` infers half-open `[lo, hi)` ranges on integral values and
propagates them through the flow, producing the **first verdict** for every
`arr[i]`. The half-open convention is the `0..n` for-of form's. Later analyses
may upgrade that verdict; none may downgrade it. The kernel interval domain it
narrows through is closed: `IntRange::to_interval` and `from_interval` are the
only place the two meet.

## In the code

| Question | File (under `crates/2-sema/`) | Entry point |
|---|---|---|
| First verdict | `axle_sema_lowering/src/hir_builder/bounds/mod.rs` | `check_index_access` |
| Ranges and narrowing | `axle_sema_lowering/src/hir_builder/bounds/` | `infer_range`, `propagate_from_condition` |
| Schedule of the later tiers | `axle_sema_passes/src/hir_analyses/schedule_bounds.rs` | `bounds_rows`, `fault_rows` |
| Interval and dominance tiers | `axle_sema_passes/src/hir_analyses/bounds/` | `range`, `bounds_dom`, `bounds_redundancy`, `relational` |
| Preheader hoist | `axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/` | `loop_bounds_hoist::run` |

## What it produces

| Goal | Artefact | Consumer |
|---|---|---|
| Bounds-guard policy | `BoundsCheckPolicy` (`Checked` \| `Elided` \| `Waived`) stamped on `HirIndexExpr.check` / `HirLValue::Index.check` | codegen emits the guard or the bare GEP |
| Range metadata | `!range !{i32 0, i32 N}` on constrained loads (a bool load is `[0, 2)`) | LLVM |
| Static diagnostics | **E0293** out-of-bounds / **E0294** negative literal index | the user, at compile time |

The three policy values name different reasons for the same absence of a guard:

| Policy | Who decided | Meaning | Seeds other proofs? |
|---|---|---|---|
| `Checked` | nobody proved it | the default; codegen emits `icmp uge idx, N → trap` where a length exists | no |
| `Elided` | the compiler | `0 ≤ idx < N` was proven | yes: a dominator set may be seeded from it |
| `Waived` | the author, under `unsafe` (`getUnchecked` / `setUnchecked`) | no guard, and nothing is inferred from it | no |

`Waived` and `Elided` both emit no guard, but the elision passes treat them
apart: the compiler never claims a bound it did not prove.

The stamp is a `Stamped<BoundsCheckPolicy>`: the policy, the system that
concluded it (`PassId`) and the rule (`Reason`).

Every elision system writes through one door per node shape,
`HirIndexExpr::set_check` and `HirLValue::set_index_check`, and the protocol is
`Stamped::concluded`: the stamp is replaced whole only when the policy moves, so
`Checked` becomes `Elided` and nothing else changes.

No system can reclassify a `Waived` access as proven or put a removed guard
back, and the **first** system to prove an access is the one it names.

One withdrawal exists, and it is not an elision system's.

Lowering's `SymbolicLengthGuard` proof under `for (i of 0..arr.length)` assumes
the header reads `arr.length` again on every turn; when the body may rebind
`arr`, `hir_passes::loops::for_of_range_end` binds the end once and puts that
guard back through `HirIndexExpr::withdraw_symbolic_length_proof` /
`HirLValue::withdraw_index_symbolic_length_proof`
(`Stamped::without_symbolic_length_proof`), which refuse every other stamp.

It runs ahead of every analysis, so no proof has been seeded from the withdrawn
elision. The rule: [the range-end page](../checks/range-and-double-await.md).

| Writer | `by` | `why` |
|---|---|---|
| lowering, a proven literal window | `Lowering` | `StaticRangeBelowLength` |
| lowering, `i < arr.length` (withdrawn when the loop end is bound once) | `Lowering` | `SymbolicLengthGuard` |
| `getUnchecked` / `setUnchecked`, a raw pointer offset | `Lowering` | `AuthorWaived` |
| an access the compiler builds in bounds | `Lowering` | `SynthesisedInBounds` |
| `range` | `Range` | `StaticRangeBelowLength` |
| `bounds_dom` / `bounds_redundancy` | `BoundsDom` / `BoundsRedundancy` | `DominatingGuard` |
| `relational` / `fault_lower` | `Relational` / `FaultLower` | `RelationalUpperAndLower` |
| `relational`, a restated loop precheck (upper half only) | `Relational` | `RelationalUpperBound` |
| `loop_bounds_hoist` | `LoopBoundsHoist` | `HoistedPrecheck` |

A helper that decides an elision returns the verdict (`#[must_use]`) and its
caller writes it through the door, so a pattern-bound `&mut` policy has no
mutator; `fact-write-outside-setter` refuses a bare `*check = …`.

The policy is stamped **at lowering**, because that is the only point the
`BoundsScope` ranges are live.

The hard errors are independent of the policy: `check_index_access` returns the
policy and raises E0293/E0294 in the same call, and a rejected literal index is an
error whether the surrounding access would have been `Elided` or not.

## The elision pipeline

A guard is elided by the first tier that can prove it. Every tier only ever flips
`Checked → Elided`, so an un-run pass keeps every guard: the conservatism runs
towards *emitting* a check, never towards dropping one.

```text
                     lowering
  arr[i] ──▶ check_index_access ──┬─ literal out of range ─▶ E0293 / E0294  (hard error)
                                  ├─ provable in BoundsScope ─▶ Elided
                                  └─ otherwise ──────────────▶ Checked
                                                                  │
        ┌─────────────────────────────────────────────────────────┘
        │   post-lowering analyses, in schedule order — each may only upgrade
        ▼
   range ──▶ bounds_dom ──▶ bounds_redundancy ──▶ relational ──▶ loop_bounds_hoist
   (interval)  (dominance)    (covering guard)    (cross-var)    (hoist to preheader)
        │                                                              │
        └──────────────────── still Checked ───────────────────────────┴─▶ codegen emits the guard
```

| Tier | Pass | Proves | Reasons over |
|---|---|---|---|
| 0 | `bounds::infer` / `propagate` (lowering) | `0 ≤ idx < N` against the live `BoundsScope` | constants and the enclosing scope |
| 1 | `hir_analyses::range` | an interval containing the index | forward interval analysis with loop widening; a cell read from a sealed table (one only its own name can write) carries the join of its writers, so `count[table[i]]` elides when every stored value fits `count` |
| 2 | `hir_analyses::bounds_dom` | an identical guard already ran on every path to the access | a region walk threading a `(base, index)` signature set as a `ScopeStack` branch bracket — no CFG is built |
| 3 | `hir_analyses::bounds_redundancy` | an earlier dominating access on the same base already covers a narrower offset | a real dominator tree over the CFG (`DomTree::from_preds`) |
| 4 | `hir_analyses::relational` | a difference-relation chain between variables | the kernel difference-bound domain |
| 4 | `relational` / `fault_lower` | a `recv.f(i) ?? d` read proven in bounds, rewritten to the unchecked access | the same proof, on container accessors |
| 5 | `hir_analyses::loop_bounds_hoist` | one preheader precheck per access group replaces the per-iteration guards — any index affine in the nest's counters, cursors and derived locals | the loop structure |

## Tier 0 — what `infer` and `propagate` know

### Ranges a source gives

| Source | Range assigned |
|---|---|
| Literal `v` | `[v, v+1)` |
| `0..N` loop induction variable | `[0, N)` |
| `if (i < 10)` then-branch | narrows `i` to `[lo, 10)` |
| the right operand of `a && b` / `a \|\| b` | narrowed by `a`'s truth / falsity |
| `x & m`, either operand provably `≥ 0` | bounded by that operand, for **any** other one |
| `for (i of L..arr.length)`, `L ≥ 0` literal | `i ≥ L` and the symbolic `i < arr.length` |
| a `let` binding's initialiser | the initialiser's range, at every later read |
| a `var` binding's initialiser, when no write in the body can reach the name | the same |

### Ranges an operation propagates

The arithmetic lives in the kernel interval domain, reached through
`axle_sema_facts::int::transfers`.

| Operation | Propagated range |
|---|---|
| `a + b`, `a - b`, `a * b`, `x << k` | the maths interval, or unknown when it does not fit the result type (`fit_or_top`) |
| `a / b` | the quotient of the endpoints when `b` excludes zero, confined like `+` |
| `a % b` | the remainder's bound: its magnitude is below `\|b\|` and it follows the sign of `a` |
| `x & m` | bounded by whichever operand is provably `≥ 0` |
| `x \| y`, `x ^ y` | the all-ones cover of two non-negative operands |

The AND-mask rule is why `arr[i & (N-1)]` against an `N`-slot array elides
regardless of `i`. Its variable-mask analogue (`x & self.mask` against a runtime
buffer) is not a constant bound and needs the relational class-invariant path
below.

### What a range is keyed on

The subject of a narrowing is a **binding**: a local or a parameter, the
[`Binding`](/crates/0-base/axle_hir/src/expr/places/place_root.rs) the null and
type scopes key on too. A parameter carries a range exactly as a local does, and
loses it on a write exactly as one does.

```
 Binding::named_by(expr)      if (i < n)       which name a proof is about   ─┐
 Binding::stored_by(target)   i = k;           which name loses its proofs   ─┼─► BoundsScope
                                                                              ├─► NullScope
                                                                              └─► TypeScope
```
 The write side
is what makes it sound: `while (n > 0) { … n = n / 10; }` proves `n > 0` at the
top of each iteration and nothing after the assignment.

A short-circuiting operator narrows the same way an `if` does, and for the same
reason: `a && b` reaches `b` only where `a` held, `a || b` only where it did not.
`d == 0 || d > 7 || seen[d] == 1` therefore reads `seen[d]` under
`d != 0 && d <= 7`.

### How long a range survives

The binding-initialiser rows are the only ones that survive past the statement
that created them, and the condition on the `var` row is what makes that sound.

- The walk runs **once, forwards**. A write invalidates the binding's range where
  the walk meets it, which is after every read it has already lowered, and a loop
  back edge puts a read before a write that has already run.
- A `let` cannot be written at all.
- A `var` is asked of the AST before the walk starts (`hir_builder::rebound`,
  `Rebind::Never`: no assignment, no compound, no `++`, no `&x` anywhere names it),
  so a binding that carries a range has no second value for a back edge to bring.
- Every other `var` carries none.

### `&x` and the address of a part

`&x` is a write channel, so the walk drops every range and length bound keyed on
the binding it names: a store through the pointer can move `x` past a proof made
earlier.

`&arr[i]` and `&obj.f` invalidate **nothing**, because `Binding::named_by` names a
binding (`Local` / `Param`) and nothing else. That is deliberate, and sound on
today's facts rather than on principle: what those two hand out is one element's
or one field's real address, and no fact reachable here is stated about either.

| Component | Why the element address cannot hurt it |
|---|---|
| the scope | it keys lengths on bindings |
| `range::eval` | answers `Interval::top()` for every `Index` read except one from a **sealed table** (below) |
| `bounds_dom` | its signature has no element leaf (`Base` and `Idx` bottom out at `Local` / `Param` / literal), which is also why its `target_invalidates` lets an element store through |

The **sealed table** (`sealed_tables`, [`sealed-tables.md`](../analyses/value-range/sealed-tables.md))
is a property of the whole function body, not a scope fact. `&arr[i]` is one of
the occurrences that unseals it, so the pointer cannot move a cell under it.

A fact keyed on an element or a field *value* **in the scope** — an interval for
`arr[i]`, a length read out of a field — makes this a hole the moment it lands.
Closing it means a key for that shape, never adding a case
at the store.

### Who reads the range

Both readers are the same range: bounds-check elision, and the narrowing-cast
refusal in `hir_builder::expr::coerce::type_ops`, so one rule serves both.

## What is guarded, by receiver kind

| Receiver | Type | Length known at | Guard when `Checked` |
|---|---|---|---|
| Inline static array | `Array{Static(N)}` | compile time | `icmp uge idx, N → axle_panic_oob(idx, N)` |
| Const-count heap buffer | `T[]` + `HirLocal::static_buf_count` | compile time | against the compile-time `N` |
| Headerless `T[N](v)` buffer | `HeapOwned<T>` | compile time (its declaring count) | against the compile-time `N` |
| Dynamic array | `T[]` | run time | loads `length` from the header at `ptr - 8`, guards against it |

Each receiver's length source is stamped as a `HirLenSource`: `Const(N)` for a
static array, `Header` for a dynamic one, and `Unknown` for a heap pointer at
lowering. The `len_source` pass later replaces `Unknown` with `Const(N)` when the
declaring local records a count, which is how a `new T[16]` buffer gets its length.

`check_index_access` reads the *receiver type* only, which is not
`Array{Static}` for a heap buffer or a dynamic `T[]`. For a dynamic `T[]` it
adds one thing from the scope: a symbolic `i < length(arr)` bound, when
`proves_len_bound` holds. It never reads the header.

Any other receiver is stamped `Checked`, so a heap buffer or dynamic array
without that proof keeps its guard out of lowering. Codegen acts on the stamp
rather than trusting the header blindly. Those accesses are the ones tiers 1–4
exist to reach.

## Why the harder tiers are shaped as they are

### Dominance (`bounds_dom`)

Two `Checked` accesses whose guards are the same comparison of the same values
re-emit the same trap: `arr[i] = arr[i] + arr[i-1]`, `a[i] op= a[i]`, and (because a
constant-length guard names no base) the row of same-capacity buffers a
struct-of-arrays stores through one index.

The pass walks each statement's expression tree in *codegen-evaluation order* (for
an `Assign` / `Compound`, the target place and its guard are walked before the
value) and stamps a later access `Elided` when an identical one strictly dominates
it on the same unconditional path with no reassignment between.

| Event | Effect on the dominator set |
|---|---|
| conditional node (`&&` / `\|\|` / `??` / ternary / `match` / call / block) | a barrier: resets it |
| binding write, `Field` / `Deref` store, `&x` | clears it |
| `arr[i]` element store | **does not** clear it — base pointer, index and length are all unchanged |

Only compile-time-length receivers participate, so the guard length is provably
identical at both sites.

### Preheader hoist (`loop_bounds_hoist`)

A loop's guards are replaced by one precheck per **access group**, evaluated before
the loop. Each guarded index is read as a canonical recurrence over the nest
(`axle_sema_facts::loops::canon`, the algebra in `axle_sema_kernel::induction`):
`invariant + Σ stride_l · j_l`, where `j_l` counts the iterations of level `l`.

#### What reads as a recurrence

- the counted **level**: a `for (i of a..b)`, a `while (i < n) { …; i += s }`, a
  C-style `for (i = e; i < n; i += s)` — `first + s·j`
  (`axle_sema_facts::loops::counted`);
- a **cursor**, a local the body steps by a literal once per iteration at its top
  level — `source = source + 3`, `out[pos++] = v` — its value on entry plus `k·j`,
  one step more when read after the increment;
- a **derived local**, `let at = first + lane * 64`, read through its initialiser
  where it was declared (`axle_sema_facts::loops::cursor`);
- an invariant place (`Local`, `Param`, a field chain, an array length), and `+`,
  `−`, unary `−`, a literal factor or shift, a widening cast over those — so
  `(y * 8 + x) * 16 + lane` distributes to strides `128` and `16`.

#### Nests and groups

A nest is one precheck: a `for-of` at the top level of a level's body whose bounds
hold for the whole region becomes an inner level, so `BlockBatch.fill` and the
quantiser's `lane` loop are checked once for the batch.

Accesses to one array whose recurrences differ by a literal are one **group**:
`px[source]`, `px[source + 1]`, `px[source + 2]` span the window `[0, 2]`.

The precheck is `HirBoundsPrecheck` (`crates/0-base/axle_hir/src/stmt/iteration/bounds_precheck.rs`):

- the nest's levels (first, limit, step, stride);
- the group's index on the first iteration of every level (`base`);
- the window and the extent.

Codegen forms the span in the width sema stamped on it, `i64` or `i128`
([`codegen/lowering/loops.md`](../../codegen/lowering/loops.md)).

#### The premises that make the precheck sound

The hoist is the only tier that **emits** a check rather than removing one, so it
is also the only one where a wrong answer aborts a correct program instead of
losing an optimisation. The precheck speaks about every index the group's formula
reaches, where a guard only ever spoke about the index actually formed. Four
premises make the two agree:

1. **The window is drawn from accesses that run on every iteration.**
   - The test is post-dominance of the loop body's entry, answered on the graph the
     shared descent builds (`crates/2-sema/axle_sema_facts/src/cfg/descent/mod.rs`) with
     the kernel's `PostDomTree` (`loop_bounds_hoist::unconditional`).
   - A body that can be left early (`return`, `throw`, a `break` or `continue` of
     its own, inside a value as well: `HirBlock::can_leave_early`) has no such access, and a level whose body can be left early carries
     no inner level.
   - A conditional access is covered only when its offset lies inside the window
     the unconditional ones drew.
2. **The loop takes every iteration its header promises.** The induction is exact
   (`loop_bounds_hoist::nest::induction_exact`):
   - its bounds fit its type;
   - a `while` / `for` compares in its induction's own type (`i: i8 < n: i32` wraps
     `i` before it reaches `n`);
   - the last step cannot pass the type's maximum (`max(limit) − 1 + step ≤ MAX`).

   A step wider than one is then counted, not refused: the precheck reads
   `⌈(limit − first) / step⌉`.
3. **The access is not conditional inside its own statement.** An access behind a
   short-circuit, a ternary or a match arm is conditional.
4. **Every formed index is the checked one.** The machine forms the index modulo
   each node's width.
   - A group computed in **one signed width** `b` is exact under a ceiling
     `L = 2^(b−1)`: every index in `[0, L)` is its own value, and a failing check
     means the loop would have trapped (the argument is in
     `axle_sema_kernel::induction::span`, checked exhaustively on four bits).
   - A group mixing widths (a narrow sum extended into a wide one is not its
     residue), or computing in an unsigned width (which wraps into the buffer
     instead of below it), keeps its guards.
   - An index that computes nothing (an induction, a place) is exact outright.
   - The kernel's `span::admit` refuses a stride, a window or a depth the `i128`
     span cannot hold.

#### What a covered access carries out of the hoist

Two things, both written by `loop_bounds_hoist::groups::flip`:

- its guard, `Elided`;
- on the **root** of its index — past the widenings that keep its value — the
  overflow claim `loop_bounds_hoist::exactness` derives.

The precheck proves the formed value lies in `[0, L)`, but its argument is
modular: the value equals the true one *modulo* the width. A wrapped sum can land
in range (`-120 - 20` is `116` in 8 bits), so the range alone licenses no verdict.

The operands' signs do, for a signed type only. An unsigned sum that wrapped
(`254 + 3` is `1` in 8 bits) lands in the covered range with both operands `≥ 0`,
so no sign argument reaches it.

The verdict is `ArithFit::Proven` or `ProvenBothWays` on the node's
`OverflowSafety` ([`value-range/arith-fit.md`](../analyses/value-range/arith-fit.md));
codegen reads it as `nsw` on a signed type.

| Expression | Result `≥ 0` and… | Proven for |
|---|---|---|
| `x + y` | one operand `≥ 0` | a signed type |
| `x + y` | both operands `≥ 0` | a signed type, both ways |
| `x - y` | `x ≥ 0` | a signed type |
| `x - y` | `x ≥ 0` and `y ≥ 0` | a signed type, both ways |
| any unsigned operation, product, shift | — | never marked: it can wrap onto any value |

An operand is known `≥ 0` when it is:

- a non-negative literal;
- an array length;
- a local `hir_analyses::relational::proven_nonneg_locals` holds under `NonnegPremise::ValuesOnly` — the literal seeds and the value proofs, not the counter self-induction, since a mark resting on a run being short would turn a wrapped add into poison (defined in `hir_analyses/bounds/relational/dataflow/nonneg.rs`);
- a value widened from an unsigned type.

`nsw` is what lets LLVM widen `sext(source + 1)` to `sext(source) + 1`: the three
reads of one cursor become one address plus constants — one interleaved load
instead of three overlapping ones. Only the root is marked; an inner node can wrap
on the way to an index that does not, and the step that moves a cursor past the
last iteration forms a value no access reads.

The mark lives exactly as long as the `Elided` beside it, and a pass that moved the
access out of the prechecked loop would owe the guard back first. Guards:

- `tests/samples/compile_pass/arrays/loop_hoist_exact_index.axle`;
- `tests/samples/compile_pass/arrays/loop_hoist_index_operand_signs.axle`;
- the `index_exactness_ir` integration test in `axle_cli`.

#### Which arrays qualify

The array itself is a **place**: a binding, or a field reached through any chain of
bindings and fields (`self.data`, `obj.plane`, `rows.luma.samples`) — the shape a
program takes once it groups related buffers rather than laying them out as flat
fields.

| Case | Verdict | Why |
|---|---|---|
| a **shared** receiver, at any level of the chain | refused | a second reference to any object in it could rebind the field underneath and swap the array; the length would then differ from the one the precheck was built from |
| a place the body rebinds (the array itself, any enclosing field, or the root binding) | refused | each moves the array out from under the access |
| a root declared inside the body | refused | it does not exist at the preheader |

A binding is rebound only under its own name, but a field is not: two receivers
may be one object (`sum(p, p)` binds both parameters to it), so
`b.samples = short` shrinks the array `a.samples[i]` reads.

A field store is therefore recorded against the storage it reaches — the root
class of the receiver's hierarchy and the field's index in the flattened layout,
which a base and a subclass view share (`loop_bounds_hoist::writes`) — and a key
is invalidated when any link of its chain names that storage, through whichever
receiver.

The same record answers for a store whose receiver no key names (`(*p).data = x`):
its storage is known even when its owner is not, so the store invalidates exactly
the keys that could read it.

#### Calls in the loop

Separately from the premise, the hoist needs the array's length to be
loop-invariant, and "the body holds no `Call` node" does not establish that. Three
things reach the array through an alias without being spelled as a call:

- a constructor;
- a `super(…)`;
- the destructor a cleanup statement invokes.

A `synchronized` block is refused with them: the monitor is where another thread
may have reallocated a shared array, and a precheck taken before it says nothing
after it.

A **named call** is exempt on one of two verdicts, never on a read of the callee's
body inside the loop scan.

##### The purity stamp

`PurityInfo::memory_effect` names a variant that **writes no memory anywhere**,
which is what `MemoryEffect::writes_nothing` answers (`axle_hir_core/src/verdict/effects/summary.rs`):
`MemoryEffect::None`, `ReadOnly`, `ArgMemRead` or `InaccessibleMemRead`. And
`PurityInfo::no_free` holds alongside it.

- `None` is claimed only for a body built from arithmetic, bit, comparison and
  unary operations (a value-position `if` among them) over its own locals,
  parameters, literals and `self`.
- `ReadOnly` / `ArgMemRead` extend the shape with reads that never write back — a
  field, an index, a deref.

Every one of the four variants holds no store, no free, no allocation and no throw,
so none has a path to any array: none can write the length header at `ptr - 8`, and
`no_free` rules out handing the block back to the allocator under the precheck.

The rule is read as the sharpest write-freedom proof and nothing weaker: a callee
`purity` put at `WriteOnly`, `ArgMemWrite`, `InaccessibleMem`,
`ArgAndInaccessibleMem` or `Unknown` is not exempt on this verdict.

`nofree`, the separate interprocedural pass that widens `no_free` across the call
graph, is the one the schedule may leave un-run, and a configuration that does so
costs precision and never a guard.

##### The stable-callee verdict (`loop_bounds_hoist::stable_callees`, in `loop_bounds_hoist/stable_callees.rs`)

A callee that stores — a branch, a counter field, an element of a scratch array —
cannot hold a purity stamp, because that stamp backs LLVM's `memory(...)` and must
not call a body that writes or may abort read-only. The hoist needs a weaker
property, so it derives its own. The callee:

- cannot free, reallocate or re-point an array;
- cannot write through a pointer;
- changes no value the precheck read, other than the field slots it reports;
- always returns or traps.

The argument, premise by premise, is in [`../analyses/effects.md`](../analyses/effects.md)
(section *Stable callees of a hoisted loop*).

The slots a stable callee stores are filed with the loop's own stores, so a bound or
an index reading one of them fails the invariance test exactly as if the loop body
had stored it. A trait call is exempt only when every declarer of the slot is
stable; a target whose bodies are not all known — an indirect call, an import, a
trait slot with no whole set of rows — is never exempt.

#### The base, and why it is substituted

The group's index on the first iteration is not rebuilt from the canonical form. It
is the reference access's own index expression with:

- each counter replaced by its first value;
- each cursor replaced by its value at the access's phase;
- each derived local replaced by its initialiser

(`loop_bounds_hoist::base`). Every other node keeps its type, so the preheader
computes the machine value the access starts from — wrapping where it wraps — and
the wrap argument starts from the value the program has.

#### Word reads

A checked `getU32BE(buf, i)` in a loop is a site like `buf[i]` whose extent is its
word's bytes: the precheck owes `max + 4 ≤ length`, and the covered call is
rewritten to its unchecked builtin — the guard is part of the intrinsic's identity
(`axle_common::word_access`). A word *store* writes the buffer, and the region scan
treats it as a relocator.

#### Pinning samples

Under `tests/samples/compile_pass/arrays/`:

| Sample | Pins |
|---|---|
| `loop_hoist_mixed_width_narrow_traps.axle` | an index formed from mixed widths |
| `loop_hoist_unsigned_narrow_no_invented_trap.axle` | an unsigned narrowing that must not invent a trap |
| `loop_hoist_while_narrow_induction_traps.axle` | a `while` whose induction wraps before the limit |
| `loop_hoist_nest_early_return.axle` | the inner level of a body that can be left early |

The first three are the three ways an index can form another value than the checked
one.

### Relational (`relational`)

A forward *must*-dataflow over the kernel difference-bound domain composes
cross-variable guards that a per-value interval cannot: `i < n` and `n ≤ a.length`
compose to `i < a.length` on a runtime-length `a`.

A guarded access that falls through its trap is itself a source of that premise:
after `a[n] = v`, `n < a.length` holds for the rest of the path.

The access's own guard is the source: the record is taken only from a guard that
emits a trap, so an elided or waived access, or one whose length has no source,
establishes nothing (`hir_analyses/bounds/relational/graph/cfg/access_fact.rs`,
[`../analyses/relational/dataflow.md`](../analyses/relational/dataflow.md) for
the dataflow that carries it).

It also runs a two-stage class-invariant engine for the SwissTable hot loop
(`self.keys[h & self.mask]`):

1. *Inference* reads the field-to-field relations a container's constructor proves
   (`keys.length == cap`, `mask == cap - 1`).
2. *Assume-guarantee verification* keeps only those every rebinding method
   (`__rehashInto`) re-establishes.

The verified set is seeded into each method, so a masked index
`slot = X & self.mask` bounds into `[0, mask] ⊂ [0, keys.length)` — **but only where
the state proves `mask ≥ 0`**. The two probe paths reach that premise differently:

```text
read path  ── while (probed < self.cap) ────────▶ cap ≥ 1 locally
write path ── while (true) ──▶ no local premise ─▶ positivity tier:
                 sole rebind __rehashInto(newCap) called only with newCap = cap·2 ≥ 1,
                 discharged at EVERY call site ──▶ cap ≥ 1 as a class invariant
```

That interprocedural discharge is *complete* rather than merely sound because an
unmarked method's rung makes the class's own methods the only possible call sites.
Full design: [`../analyses/relational.md`](../analyses/relational.md).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Tier-0 proof for a heap buffer or dynamic `T[]` from its `[ capacity \| length ]` header | not made: `check_index_access` reads the receiver type, never the header, so tiers 1–4 carry it and an unproven access keeps its guard | a header-aware fact in `hir_builder/bounds/mod.rs` |
| Positivity discharge for a class whose rebinding setter is reachable from outside the class | the discharge needs every incoming edge enumerated; the method's rung is what rules an outside edge out, so the two are coupled | the call-graph survey in `hir_analyses/bounds/relational/container/positivity_discharge.rs` |
| Dominance across a conditional node | path-local by design: any conditional node resets the set | the merge reasoning of tiers 1 and 4 |
| `range_check` | a different concern despite the name: it gates non-`Range<T>` for-of iterables (E0517) | |

**Which way the tiers are conservative.** Tiers 1–4 only write `Checked →
Elided`, so a bug or an un-run pass loses an optimisation and admits no
out-of-bounds access. Tier 5 is the exception: it emits a precheck, so its
failure mode is a trap on a correct program.

## See also

- [`../analyses/value-range.md`](../analyses/value-range.md) — the `range` / `div_guard` / `bounds_dom` interval tier in full
- [`../analyses/relational.md`](../analyses/relational.md) — the cross-variable tier and the class-invariant engine
- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the `range_check` blocking check (E0517 iterables)
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — `!range` LLVM metadata
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md) — the `[ capacity | length ]` header the runtime guard reads
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds
