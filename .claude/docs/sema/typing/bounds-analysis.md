# Bounds analysis — `bounds/infer` + `bounds/propagate`

`hir_builder/bounds/` infers `[lo, hi]` ranges on integral values and propagates
them through the flow, producing the first bounds-guard verdict for every
`arr[i]`. Five later analyses may upgrade that verdict; none may downgrade it.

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
| 1 | `hir_analyses::range` | an interval containing the index | forward interval analysis with loop widening |
| 2 | `hir_analyses::bounds_dom` | an identical guard already dominates | the kernel dominator tree |
| 3 | `hir_analyses::bounds_redundancy` | an earlier dominating access on the same base already covers a narrower offset | the kernel dominator tree |
| 4 | `hir_analyses::relational` | a difference-relation chain between variables | the kernel difference-bound domain |
| 5 | `hir_analyses::loop_bounds_hoist` | one preheader precheck replaces the per-iteration guard | the loop structure |

### Tier 0 — what `infer` and `propagate` know

| Source | Range assigned |
|---|---|
| Literal `v` | `[v, v+1)` |
| `0..N` loop induction variable | `[0, N)` |
| `if (i < 10)` then-branch | narrows `i` to `[lo, 10)` |
| the right operand of `a && b` / `a \|\| b` | narrowed by `a`'s truth / falsity |
| `x & C`, `C` a non-negative constant | `[0, C]` for **any** `x` — masking clears the high bits |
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

**Preheader hoist (`loop_bounds_hoist`).** A counted loop's `arr[i]` guard is
loop-invariant: if `n <= arr.length` holds once at entry then every `i` in
`[0, n)` is in bounds. The pass replaces the per-iteration guard with that one
precheck before the loop.

It is the only tier that **emits** a check rather than removing one, so it is
also the only one where a wrong answer aborts a correct program instead of
losing an optimisation. The precheck is stronger than the guards it replaces —
it speaks about every index in the range, where a guard only ever spoke about
the index actually reached — and those two readings differ exactly when some
index in the range is never reached. The premise that closes the gap is that
**some `arr[i]` runs on every iteration**: then a bound past the length reaches
the offending index in the original too, and the precheck moves the abort to the
preheader rather than inventing it.

That premise has three parts, and each is its own way to get it wrong:

1. **The access runs on every iteration** — post-dominance of the loop body's
   entry, answered on the graph the shared descent builds
   (`crates/2-sema/axle_hir_facts/src/cfg/descent.rs`) with the kernel's
   `PostDomTree`.
2. **The loop reaches every index in the range** — post-dominance answers "on
   every iteration that happens", which a `return` or a `throw` in the body
   satisfies while the loop runs once. Both are refused outright.
3. **The access is not conditional inside its own statement** — a statement that
   always runs may still evaluate only part of itself, so an access behind a
   short-circuit, a ternary or a match arm is refused one level down.

A body the descent cannot model contributes no premise, so the loop keeps its
guards.

Separately from the premise, the hoist needs the array's length to be
loop-invariant, and "the body holds no `Call` node" does not establish that: a
constructor, a `super(…)`, and the destructor a cleanup statement invokes are
each an ordinary call that can reach the array through an alias, and none of
them is spelled as one.

**Relational (`relational`).** A forward *must*-dataflow over the kernel
difference-bound domain composes cross-variable guards that a per-value interval
cannot: `i < n` and `n ≤ a.length` compose to `i < a.length` on a
runtime-length `a`.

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
