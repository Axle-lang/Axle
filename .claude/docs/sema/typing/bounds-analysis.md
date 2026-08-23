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
| `x & C`, `C` a non-negative constant | `[0, C]` for **any** `x` — masking clears the high bits |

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

**Dominance (`bounds_dom`).** Two identical `Checked` accesses to the same
static-length receiver and the same index re-emit the same trap — `arr[i] =
arr[i] + arr[i-1]`, `a[i] op= a[i]`. The pass walks each statement's expression
tree in *codegen-evaluation order* (for an `Assign` / `Compound`, the target
place and its guard are walked before the value) and stamps a later access
`Elided` when an identical one strictly dominates it on the same unconditional
path with no reassignment between. Conditional nodes (`&&` / `||` / `??` /
ternary / `match` / call / block) are barriers that reset the dominator set; a
binding write, a `Field` / `Deref` store, or `&x` clears it. An `arr[i]` element
store does **not** clear it — base pointer, index and length are all unchanged
by it. Only compile-time-length receivers participate, so the guard length is
provably identical at both sites.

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
E0519 `__`-method privacy makes the class's own methods the only possible call
sites. Full design: [`../analyses/relational.md`](../analyses/relational.md).

## Limits

- **The policy is decided from the receiver type, not the value.** A heap buffer
  or dynamic `T[]` gets no tier-0 proof even when the index is obviously in
  range, because `check_index_access` never inspects the header. Recovering
  those is tiers 1–4's whole purpose, and anything they cannot prove keeps its
  guard.
- **Only `Checked → Elided`.** No tier can introduce a guard, so a bug in one
  loses an optimisation rather than admitting an out-of-bounds access. An un-run
  or gated-out pass is therefore always safe.
- **Dominance is path-local.** Any conditional node resets the dominator set, so
  a guard inside an `if` never covers one after it. This is deliberate: proving
  otherwise needs the merge reasoning tiers 1 and 4 provide.
- **Class invariants need a rebinding-method survey.** The inference tier is only
  as complete as the set of methods it verifies against; a container whose
  private rebind is reachable from outside its own class would break the
  positivity discharge. E0519 is what rules that out, so the two are coupled.
- **`range_check` is a different concern.** It gates non-`Range<T>` for-of
  iterables (E0517), not index bounds. The name collision is unfortunate.

## See also

- [`../analyses/value-range.md`](../analyses/value-range.md) — the `range` / `div_guard` / `bounds_dom` interval tier in full
- [`../analyses/relational.md`](../analyses/relational.md) — the cross-variable tier and the class-invariant engine
- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the `range_check` blocking check (E0517 iterables)
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — `!range` LLVM metadata
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md) — the `[ capacity | length ]` header the runtime guard reads
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds
