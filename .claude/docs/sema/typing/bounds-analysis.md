# Bounds analysis — `bounds/infer` + `bounds/propagate`

`hir_builder/bounds/` infers half-open `[lo, hi)` ranges on integral values and
propagates them through the flow, producing the first bounds-guard verdict for
every `arr[i]`. The half-open convention is the `0..n` for-of form's; the kernel
interval domain it narrows through is closed, and `IntRange::to_interval` /
`from_interval` are the only place the two meet. Five later analyses may upgrade
that verdict; none may downgrade it.

## What it produces

| Goal | Artefact | Consumer |
|---|---|---|
| Bounds-guard policy | `BoundsCheckPolicy` (`Elided` \| `Checked`) stamped on `HirIndexExpr.check` / `HirLValue::Index.check` | codegen emits the guard or the bare GEP |
| Range metadata | `!range !{i32 0, i32 N}` on constrained loads (a bool load is `[0, 2)`) | LLVM |
| Static diagnostics | **E0293** out-of-bounds / **E0294** negative literal index | the user, at compile time |

The policy is stamped **at lowering**, because that is the only point the
`BoundsScope` ranges are live. The hard errors are independent of the policy:
`check_index_access` returns the policy and raises E0293/E0294 in the same call,
and a rejected literal index is an error whether the surrounding access would
have been `Elided` or not.

## The elision pipeline

A guard is elided by the first tier that can prove it. Every tier only ever
flips `Checked → Elided`, so an un-run pass keeps every guard — the conservatism
runs towards *emitting* a check, never towards dropping one.

```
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
| 5 | `hir_analyses::loop_bounds_hoist` | one preheader precheck per access group replaces the per-iteration guards — any index affine in the nest's counters, cursors and derived locals | the loop structure |

### Tier 0 — what `infer` and `propagate` know

| Source | Range assigned |
|---|---|
| Literal `v` | `[v, v+1)` |
| `0..N` loop induction variable | `[0, N)` |
| `if (i < 10)` then-branch | narrows `i` to `[lo, 10)` |
| the right operand of `a && b` / `a \|\| b` | narrowed by `a`'s truth / falsity |
| `x & C`, `C` a non-negative constant | `[0, C+1)` for **any** `x` — masking clears the high bits |
| a `const` binding's initialiser | the initialiser's range, at every later read |
| a `let` binding's initialiser, when no write in the body can reach the name | the same |

The subject of a narrowing is a **binding**, a `PlaceKey` that is a `Local`
or a `Param` — the same sum the null and type scopes key on. A parameter
carries a range exactly as a local does, and dies on a write exactly as one
does; the write side is what makes it sound, since `while (n > 0) { … n = n /
10; }` proves `n > 0` at the top of each iteration and nothing after the
assignment.

A short-circuiting operator narrows the same way an `if` does, and for the
same reason: `a && b` reaches `b` only where `a` held, `a || b` only where it
did not. `d == 0 || d > 7 || seen[d] == 1` therefore reads `seen[d]` under
`d != 0 && d <= 7`.

The last two rows of the table are the only ones that survive past the
statement that created them, and the condition on the second is what makes
that sound. The
walk runs **once, forwards**: a write invalidates the binding's range where
the walk meets it, which is after every read it has already lowered, and a
loop back edge puts a read before a write that has already run. A `const`
cannot be written at all; a `let` is asked of the AST before the walk starts
(`hir_builder::rebound`, `Rebind::Never` — no assignment, no compound, no
`++`, no `&x` anywhere names it), so a binding that carries a range has no
second value for a back edge to bring. Every other `let` carries none.

`&x` is a write channel, so the walk drops every range and length bound keyed on
the binding it names: a store through the pointer can move `x` past a proof made
earlier. `&arr[i]` and `&obj.f` invalidate **nothing**, because `place_key_of`
names a binding (`Local` / `Param`) and nothing else. That is deliberate, and
sound on today's facts rather than on principle: what those two hand out is one
element's or one field's real address, and no fact reachable here is stated about
either. The scope keys lengths on bindings; `range::eval` answers
`Interval::top()` for every `Index` read except one from a **sealed table**, whose
cells hold the join of their writers (`sealed_tables`, see
[`../analyses/value-range/range.md`](../analyses/value-range/range.md#element-intervals-of-sealed-tables)).
That fact is not a scope fact: it is a property of the whole function body, and
`&arr[i]` is one of the occurrences that unseals the table, so the pointer cannot
move a cell under it. `bounds_dom`'s signature has no element leaf (`Base` and `Idx`
bottom out at `Local` / `Param` / literal), which is also why its
`target_invalidates` lets an element store through. A fact keyed on an element or
a field *value* **in the scope** — an interval for `arr[i]`, a length read out of a
field — makes this a hole the moment it lands, and closing it means giving
`place_key_of` a key for that shape, never adding a case at the store.

Both readers are the same range: bounds-check elision, and the narrowing-cast
refusal in `hir_builder::expr::coerce::type_ops` — which is why widening the
rule to a `let` closed a diagnostic gap without a new analysis.

| Operation | Propagated range |
|---|---|
| `a + b` | `[a.lo + b.lo, a.hi + b.hi)`, with overflow check |
| `a * b` | monotone when both signs are known, else `[-MAX, MAX]` |
| `a % b` | `[0, b.hi)` when `a >= 0` and `b > 0` |

The AND-mask rule is why `arr[i & (N-1)]` against an `N`-slot array elides
regardless of `i`. Its variable-mask analogue (`x & self.mask` against a runtime
buffer) is not a constant and needs the relational class-invariant path below.

## What is guarded, by receiver kind

| Receiver | Type | Length known at | Guard when `Checked` |
|---|---|---|---|
| Inline static array | `Array{Static(N)}` | compile time | `icmp uge idx, N → axle_panic_oob(idx, N)` |
| Const-count heap buffer | `T[]` + `HirLocal::static_buf_count` | compile time | against the compile-time `N` |
| Headerless `T[N](v)` buffer | `HeapOwned<T>` | compile time (its declaring count) | against the compile-time `N` |
| Dynamic array | `T[]` | run time | loads `length` from the header at `ptr - 8`, guards against it |

`check_index_access` inspects only the *receiver type*, which is not
`Array{Static}` for a heap buffer or a dynamic `T[]`, so it returns no
compile-time proof for either and their `Checked` policy stands out of lowering.
Codegen acts on it rather than trusting the header blindly. Those accesses are
the ones tier 4 exists to reach.

## Why the harder tiers are shaped as they are

**Dominance (`bounds_dom`).** Two `Checked` accesses whose guards are the same
comparison of the same values re-emit the same trap — `arr[i] = arr[i] +
arr[i-1]`, `a[i] op= a[i]`, and (because a constant-length guard names no base)
the row of same-capacity buffers a struct-of-arrays stores through one index. The pass walks each statement's expression
tree in *codegen-evaluation order* (for an `Assign` / `Compound`, the target
place and its guard are walked before the value) and stamps a later access
`Elided` when an identical one strictly dominates it on the same unconditional
path with no reassignment between. Conditional nodes (`&&` / `||` / `??` /
ternary / `match` / call / block) are barriers that reset the dominator set; a
binding write, a `Field` / `Deref` store, or `&x` clears it. An `arr[i]` element
store does **not** clear it — base pointer, index and length are all unchanged
by it. Only compile-time-length receivers participate, so the guard length is
provably identical at both sites.

**Preheader hoist (`loop_bounds_hoist`).** A loop's guards are replaced by one
precheck per **access group**, evaluated before the loop. Each guarded index is
read as a canonical recurrence over the nest (`axle_hir_facts::loops::canon`,
the algebra in `axle_sema_kernel::induction`): `invariant + Σ stride_l · j_l`,
where `j_l` counts the iterations of level `l`. What reads that way:

- the counted **level**: a `for (i of a..b)`, a `while (i < n) { …; i += s }`, a
  C-style `for (i = e; i < n; i += s)` — `first + s·j`
  (`axle_hir_facts::loops::counted`);
- a **cursor**, a local the body steps by a literal once per iteration at its
  top level — `source = source + 3`, `out[pos++] = v` — its value on entry plus
  `k·j`, one step more when read after the increment;
- a **derived local**, `let at = first + lane * 64`, read through its
  initialiser where it was declared (`axle_hir_facts::loops::cursor`);
- an invariant place (`Local`, `Param`, a field chain, an array length), and
  `+`, `−`, unary `−`, a literal factor or shift, a widening cast over those —
  so `(y * 8 + x) * 16 + lane` distributes to strides `128` and `16`.

A nest is one precheck: a `for-of` at the top level of a level's body whose
bounds hold for the whole region becomes an inner level, so `BlockBatch.fill`
and the quantiser's `lane` loop are checked once for the batch.

Accesses to one array whose recurrences differ by a literal are one **group**:
`px[source]`, `px[source + 1]`, `px[source + 2]` span the window `[0, 2]`. The
precheck is `HirBoundsPrecheck` (`crates/0-base/axle_hir/src/stmt/bounds_precheck.rs`)
— the nest's levels (first, limit, step, stride), the group's index on the first
iteration of every level (`base`), the window and the extent — and codegen forms
the span in the width sema stamped on it, `i64` or `i128`
(`codegen/lowering/loops.md`).

It is the only tier that **emits** a check rather than removing one, so it is
also the only one where a wrong answer aborts a correct program instead of
losing an optimisation. The precheck speaks about every index the group's
formula reaches, where a guard only ever spoke about the index actually formed.
The premises that make the two agree:

1. **The window is drawn from accesses that run on every iteration** —
   post-dominance of the loop body's entry, answered on the graph the shared
   descent builds (`crates/2-sema/axle_hir_facts/src/cfg/descent.rs`) with the
   kernel's `PostDomTree` (`loop_bounds_hoist::unconditional`). A body that can
   be left early (`return`, `throw`, a `break` or `continue` of its own) has no
   such access, and a level whose body can be left early carries no inner level.
   A conditional access is covered only when its offset lies inside the window
   the unconditional ones drew.
2. **The loop takes every iteration its header promises** — the induction is
   exact (`loop_bounds_hoist::nest::induction_exact`): its bounds fit its type,
   a `while` / `for` compares in its induction's own type (`i: i8 < n: i32`
   wraps `i` before it reaches `n`), and the last step cannot pass the type's
   maximum (`max(limit) − 1 + step ≤ MAX`). A step wider than one is then
   counted, not refused: the precheck reads `⌈(limit − first) / step⌉`.
3. **The access is not conditional inside its own statement** — an access
   behind a short-circuit, a ternary or a match arm is conditional.
4. **Every formed index is the checked one.** The machine forms the index modulo
   each node's width. A group computed in **one signed width** `b` is exact
   under a ceiling `L = 2^(b−1)`: every index in `[0, L)` is its own value, and a
   failing check means the loop would have trapped (the argument is in
   `axle_sema_kernel::induction::span`, checked exhaustively on four bits). A
   group mixing widths — a narrow sum extended into a wide one is not its residue
   — or computing in an unsigned width, which wraps into the buffer instead of
   below it, keeps its guards. An index that computes nothing (an induction, a
   place) is exact outright. The kernel's `span::admit` refuses a stride, a
   window or a depth the `i128` span cannot hold.

A covered access carries two things out of the hoist, both written by
`loop_bounds_hoist::groups::flip`: its guard, `Elided`, and on the **root** of
its index — past the widenings that keep its value — the overflow claim
`loop_bounds_hoist::exactness` derives. The precheck proves the formed value
lies in `[0, L)`, but its argument is modular: the value equals the true one
*modulo* the width, so a wrapped sum can land in range (`-120 - 20` is `116` in
8 bits) and the range alone licenses no flag. The operands' signs do. With a
result `≥ 0`, `x + y` cannot have overflowed as signed when one operand is
`≥ 0` (`NoSignedWrap`, `nsw`), and is exact unsigned too when both are
(`NoWrap`, `nsw nuw`); `x - y` is `nsw` when `x ≥ 0` and `nsw nuw` when
`y ≥ 0` as well. A product or a shift can wrap onto any value, so neither is
ever marked. An operand is known `≥ 0` when it is a non-negative literal, an
array length, a local `index_signedness::compute_nonneg_locals` holds, or a
value widened from an unsigned type.

`nsw` is what lets LLVM widen `sext(source + 1)` to `sext(source) + 1`: the
three reads of one cursor become one address plus constants — one interleaved
load instead of three overlapping ones. Only the root is marked; an inner node
can wrap on the way to an index that does not, and the step that moves a cursor
past the last iteration forms a value no access reads. The mark lives exactly as
long as the `Elided` beside it, and a pass that moved the access out of the
prechecked loop would owe the guard back first
(`tests/samples/compile_pass/arrays/loop_hoist_exact_index.axle`,
`tests/samples/compile_pass/arrays/loop_hoist_index_operand_signs.axle`, and the
`index_exactness_ir` integration test in `axle_cli`).

The array itself is a **place**: a binding, or a field reached through any
chain of bindings and fields (`self.data`, `obj.plane`, `rows.luma.samples`) —
the shape a program takes once it groups related buffers rather than laying
them out as flat fields. A **shared** receiver is refused at every level of the chain,
because a second reference to any object in it could rebind the field
underneath and swap the array; the length would then be a different length than
the one the precheck was built from. A place the body rebinds — the array
itself, any enclosing field, or the root binding, all of which move the array
out from under the access — is refused the same way, as is a root declared
inside the body, which does not exist at the preheader.

A binding is rebound only under its own name, but a field is not: two receivers
may be one object (`sum(p, p)` binds both parameters to it), so
`b.samples = short` shrinks the array `a.samples[i]` reads. A field store is
therefore recorded against the storage it reaches — the root class of the
receiver's hierarchy and the field's index in the flattened layout, which a base
and a subclass view share (`loop_bounds_hoist::writes`) — and a key is
invalidated when any link of its chain names that storage, through whichever
receiver. The same record answers for a store whose receiver no key names
(`(*p).data = x`): its storage is known even when its owner is not, so the store
invalidates exactly the keys that could read it.

Separately from the premise, the hoist needs the array's length to be
loop-invariant, and "the body holds no `Call` node" does not establish that: a
constructor, a `super(…)`, and the destructor a cleanup statement invokes are
each an ordinary call that can reach the array through an alias, and none of
them is spelled as one. A `synchronized` block is refused with them: the monitor is where another
thread may have reallocated a shared array, and a precheck taken before it says
nothing after it.

A **named call** is judged on the one stamp that answers the question in a
single read, never on the callee's own body read here: whether
`PurityInfo::memory_effect` names a variant that **writes no memory anywhere**
— `MemoryEffect::None`, `ReadOnly`, `ArgMemRead` or `InaccessibleMemRead` — and
`PurityInfo::no_free` holds alongside it. `None` is claimed only for a body
built from arithmetic, bit, comparison and unary operations (a value-position
`if` among them — `purity` visits a `Ternary`'s condition and both branches
through itself, exactly as it folds a sequence of statements, rather than
handing the whole node to a predicate that does not recognise the shape) over
its own locals, parameters, literals and `self` — a global use included, since
sema stamps the constant on the `HirGlobal` and codegen materialises it rather
than loading storage. `ReadOnly` / `ArgMemRead` extend the same shape with
reads that never write back — a field, an index, a deref — so a callee built
entirely from a conditional choice over its own parameters' fields
(`quantizeWith`: a value-position `if` whose operands are a struct parameter's
own fields) reaches `ArgMemRead` rather than `Unknown`. Every one of the four
variants holds no store, no free, no allocation and no throw, so none has a
path to any array: none can write the length header at `ptr - 8`, and
`no_free` rules out handing the block back to the allocator under the
precheck.

The rule is read as the sharpest write-freedom proof and nothing weaker. A
callee `purity` put at `WriteOnly`, `ArgMemWrite`, `InaccessibleMem`,
`ArgAndInaccessibleMem` or `Unknown` keeps the guard — each names a write on
some location, or is the schedule-off default — which is the conservative
direction for a pass whose failure mode is a trap on a correct program. A
target that carries no referenceable `FunctionId` — a method, an indirect call
— is never looked up and keeps it too. `purity`'s own memory-effect
classification is mandatory, so this reading always sees it; `nofree`, the
separate interprocedural pass that widens `no_free` across the call graph, is
the one the schedule may leave un-run, and a configuration that does so costs
precision and never a guard.

**The base, and why it is substituted.** The group's index on the first
iteration is not rebuilt from the canonical form: it is the reference access's
own index expression with each counter replaced by its first value, each cursor
by its value at the access's phase and each derived local by its initialiser
(`loop_bounds_hoist::base`). Every other node keeps its type, so the preheader
computes the machine value the access starts from — wrapping where it wraps —
and the wrap argument starts from the value the program has.

**Word reads.** A checked `getU32BE(buf, i)` in a loop is a site like `buf[i]`
whose extent is its word's bytes: the precheck owes `max + 4 ≤ length`, and the
covered call is rewritten to its unchecked builtin — the guard is part of the
intrinsic's identity (`axle_common::word_access`). A word *store* writes the
buffer, and the region scan treats it as a relocator.

The samples `loop_hoist_mixed_width_narrow_traps.axle`,
`loop_hoist_unsigned_narrow_no_invented_trap.axle` and
`loop_hoist_while_narrow_induction_traps.axle` (under `tests/samples/compile_pass/arrays/`)
pin the three ways an index
can form another value than the checked one; `loop_hoist_nest_early_return.axle`
pins the inner level of a body that can be left early.

**Relational (`relational`).** A forward *must*-dataflow over the kernel
difference-bound domain composes cross-variable guards that a per-value interval
cannot: `i < n` and `n ≤ a.length` compose to `i < a.length` on a
runtime-length `a`. A guarded access that falls through its trap is itself a
source of that premise: after `a[n] = v`, `n < a.length` holds for the rest of
the path (see "Access-established bounds" in
[`../analyses/relational/dataflow.md`](../analyses/relational/dataflow.md)).

It also runs a two-stage class-invariant engine for the SwissTable hot loop
(`self.keys[h & self.mask]`). *Inference* reads the field-to-field relations a
container's constructor proves (`keys.length == cap`, `mask == cap - 1`);
*assume-guarantee verification* keeps only those every rebinding method
(`__rehashInto`) re-establishes. The verified set is seeded into each method, so
a masked index `slot = X & self.mask` bounds into `[0, mask] ⊂ [0, keys.length)`
— **but only where the state proves `mask ≥ 0`**. The two probe paths reach that
premise differently:

```
read path  ── while (probed < self.cap) ────────▶ cap ≥ 1 locally
write path ── while (true) ──▶ no local premise ─▶ positivity tier:
                 sole rebind __rehashInto(newCap) called only with newCap = cap·2 ≥ 1,
                 discharged at EVERY call site ──▶ cap ≥ 1 as a class invariant
```

That interprocedural discharge is *complete* rather than merely sound because
an unmarked method's rung makes the class's own methods the only possible call
sites. Full design: [`../analyses/relational.md`](../analyses/relational.md).

## Limits

- **The policy is decided from the receiver type, not the value.** A heap buffer
  or dynamic `T[]` gets no tier-0 proof even when the index is obviously in
  range, because `check_index_access` never inspects the header. Recovering
  those is tiers 1–4's whole purpose, and anything they cannot prove keeps its
  guard.
- **Tiers 1–4 only ever write `Checked → Elided`.** None of them can introduce a
  guard, so a bug in one loses an optimisation rather than admitting an
  out-of-bounds access, and an un-run or gated-out pass is safe by construction.
  Tier 5 is the exception and is the one to read carefully: it emits a
  preheader precheck, so its failure mode is a trap on a correct program, not a
  missing trap on an incorrect one.
- **Dominance is path-local.** Any conditional node resets the dominator set, so
  a guard inside an `if` never covers one after it. This is deliberate: proving
  otherwise needs the merge reasoning tiers 1 and 4 provide.
- **Class invariants need a rebinding-method survey.** The inference tier is only
  as complete as the set of methods it verifies against; a container whose
  private rebind is reachable from outside its own class would break the
  positivity discharge. The ladder is what rules that out, so the two are coupled.
- **`range_check` is a different concern.** It gates non-`Range<T>` for-of
  iterables (E0517), not index bounds. The name collision is unfortunate.

## See also

- [`../analyses/value-range.md`](../analyses/value-range.md) — the `range` / `div_guard` / `bounds_dom` interval tier in full
- [`../analyses/relational.md`](../analyses/relational.md) — the cross-variable tier and the class-invariant engine
- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the `range_check` blocking check (E0517 iterables)
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — `!range` LLVM metadata
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md) — the `[ capacity | length ]` header the runtime guard reads
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Tier-0 proof for a dynamic `T[]` from its `[ capacity \| length ]` header | not made: `check_index_access` reads the receiver type, never the header | tiers 1–4 carry this today; a header-aware fact would enter `hir_builder/bounds/mod.rs` |
| Positivity discharge for a class whose rebinding setter is reachable from outside the class | the discharge needs every incoming edge to be enumerated; an unenumerated edge leaves the invariant unproven | the call-graph survey in `hir_analyses/bounds/relational/container/positivity_discharge.rs` |
