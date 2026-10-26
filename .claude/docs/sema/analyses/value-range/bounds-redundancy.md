# Bounds-check redundancy — dominance + affine coverage

`hir_analyses::bounds_redundancy` (`hir_analyses/bounds/bounds_redundancy/`) is
one tier of the bounds-elision ladder, run after `range` and `bounds_dom`. Where [`bounds-dom.md`](bounds-dom.md) elides a
**textually identical** guard, this elides a *different* one: an `arr[v + kA]`
whose guard is already covered by an earlier, dominating guard `arr[v + kD]` on
the same array base with `kD >= kA`. It targets the monotonic-index shape a
stencil or a sweep produces — the widest index's guard, resolved first, covers
every narrower index on the same base.

```text
  a[i + 2] = a[i] + a[i + 1]          v = i, proven i >= 0 (index_signedness)

  D  a[i + 2]   Checked  guard: 0 <= i + 2 < len, emitted once
  A  a[i]       Elided   kA = 0 <= kD = 2, lower bound 0 <= i holds
  A  a[i + 1]   Elided   kA = 1 <= kD = 2, lower bound 0 <= i + 1 holds
```

## The rule

A later access `A = base[v + kA]` is stamped `Elided` only when some access
`D = base[v + kD]` satisfies all of:

1. **Same base, provably unchanged** — one binding, never reassigned or
   address-taken in the function, so both name the same array object and the
   guard length is identical at both.
2. **Same affine variable** `v`, or both constant-indexed.
3. **`D` runs first and was itself checked** — earlier in the same basic block,
   or in a block that strictly dominates `A`'s
   (`axle_sema_kernel::graph::dominators::DomTree::from_preds`). An
   already-`Elided` `D` emits no predicate and the stamp records no reason, so
   it cannot be inherited: it may have gone because sema proved the bound or
   because an `unsafe { getUnchecked(…) }` waived it.
4. **`D` covers `A`'s upper bound** — `kD >= kA`.
5. **`A`'s lower bound holds independently** — `kA >= 0`, and where the index
   has an affine variable `v`, `v` proven `>= 0` (the `index_signedness` stamp,
   read as `HirFunction::nonneg_locals`; a purely constant index needs neither).
6. **`v` holds the same value at both** — the affine variable is rejected at
   recognition when the body writes it, so the `v` `D` guarded is the `v` `A`
   indexes with.

Then `0 <= v + kA <= v + kD < len`, so `A`'s guard is redundant.

Rule 6 restates what rule 5 already implies — `nonneg_locals` drops any local
the body writes — so it changes no emitted guard. It is kept so the coverage
argument does not depend on that coincidence: a refinement that admitted a
written-but-provably-positive local would otherwise un-guard an overrun here.

## What it reaches that `bounds_dom` cannot

`bounds_dom` compares two guards for identity: it elides `a[i]` after `a[i]`,
and only for a compile-time-length receiver, whose guard names a constant and so
covers a whole row of same-capacity buffers. This tier compares two *offsets on
a shared induction* instead, so a stencil walking one index across a window —
`a[i + 2] = a[i] + a[i + 1]` — elides both narrow reads behind the wide write's
single guard, and it does so on a **runtime-length `T[]`**, whose guard length
`range` cannot fold statically and `bounds_dom` does not touch. LLVM cannot see
the coverage across the runtime guards; sema, with the induction's proven
non-negativity and the CFG dominance, can.

## Stamp and cost

The only durable output is `BoundsCheckPolicy::Elided`, on the same
`HirIndexExpr.check` / `HirLValue::Index.check` field [`range`](range.md) and
[`bounds-dom`](bounds-dom.md) write; codegen reads it at
`crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs` unchanged. The
pass reads `index_signedness`'s stamp rather than recomputing it, so the two
stay one proof. It only ever writes `Elided` — an un-run pass, or any access it
cannot prove covered, keeps the conservative guard.

## Guards

`crates/6-tools/axle_cli/tests/integration/bounds_redundancy_ir.rs` reads
`tests/samples/compile_pass/optimize/bounds_redundancy_covered.axle` against
`bounds_redundancy_uncovered.axle`: both index one dynamic `i32[]` with the
constant indices `{0, 1, 2}`, differing only in order, and the covered sample
must carry strictly fewer `axle_panic_oob` traps. `bounds_redundancy_stencil.axle`
exercises the affine `i + k` shape over a `for`-of range induction and runs
(`EXPECTED_EXIT: 21`). Rule 6's stability is pinned by
`bounds_redundancy_rebound_index.axle`. The recognisers are pinned by the unit
tests in `bounds_redundancy/mod.rs` (the pass body is `run.rs`) and `bounds_redundancy/access.rs` — the
latter's `test_affine_of_rejects_a_reassigned_index_variable` is rule 6.

## See also

- [range.md](range.md) — the interval tier
- [bounds-dom.md](bounds-dom.md) — the identical-guard tier
- [../relational.md](../relational.md) — the cross-variable tier
- [../../typing/bounds-analysis.md](../../typing/bounds-analysis.md) — the whole
  elision ladder

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Covering `D` elided by `unsafe { getUnchecked(…) }` | Never inherited: an already-`Elided` `D` records no reason (rule 3) | Would need a stamped reason on `Elided` to be trusted as a cover |
| Affine indices with a non-constant coefficient (`5 * i`) or `lit - local` | Untracked by `affine_index`; the access keeps its guard | `bounds/relational/graph/extract.rs` (`affine_index`) would have to recognise the shape |
| Covers across two different induction variables (`a[i + 1]` against `a[j]`) | Not covered: rule 2 needs the same `v` | Would need a relation between `i` and `j`, the territory of [`../relational.md`](../relational.md) |
| Function containing a construct the CFG builder refuses to wire | Bails the whole function; every guard stays `Checked` | `bounds_redundancy/scan.rs` (the builder refusal path) |
