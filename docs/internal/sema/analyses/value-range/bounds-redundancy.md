# Bounds-check redundancy — dominance + affine coverage

**What.** The `bounds_redundancy` tier: an earlier, wider guard covers a later, narrower one.

**Why.** The stencil or sweep shape pays one guard instead of one per offset.

**How to read it.** The six-part rule, how the pass runs, the stamp and journal, the guards.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `check` (`BoundsCheckPolicy`) on `HirIndexExpr` / `HirLValue::Index` | `bounds_redundancy` | `0 <= v + kA <= v + kD < len` | codegen `mem/index/gep.rs` | stays `Checked`; the journal names the closest condition |

`hir_analyses::bounds_redundancy`
(`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/bounds_redundancy/`) is one tier
of the bounds-elision ladder, run after `range` and `bounds_dom`. Where
[`bounds-dom.md`](bounds-dom.md) elides a **textually identical** guard, this
elides a *different* one: an `arr[v + kA]` whose guard is already covered by an
earlier, dominating guard `arr[v + kD]` on the same array base with `kD >= kA`. It
targets the monotonic-index shape a stencil or a sweep produces — the widest
index's guard, resolved first, covers every narrower index on the same base.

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
   already-`Elided` `D` emits no predicate and the stamp records no reason, so it
   cannot be inherited: it may have gone because sema proved the bound or because
   an `unsafe { getUnchecked(…) }` waived it.
4. **`D` covers `A`'s upper bound** — `kD >= kA`.
5. **`A`'s lower bound holds independently** — `kA >= 0`, and where the index has
   an affine variable `v`, `v` proven `>= 0` by the lower-bound witness
   `relational::proven_nonneg_locals` (literal seeds plus relational
   self-induction; a purely constant index needs neither).
6. **`v` holds the same value at both** — the affine variable is rejected at
   recognition when the body writes it, so the `v` `D` guarded is the `v` `A`
   indexes with.

Then `0 <= v + kA <= v + kD < len`, so `A`'s guard is redundant.

Rule 6 is not implied by rule 5. The relational witness proves written locals
non-negative (`i = i + 1` keeps `i >= 0`), and non-negative is not unchanged:
rule 6 is what keeps a re-assigned index from inheriting the guard of its old
value (`a[v + 2]; v = 100000; a[v];` stays checked).

## How the pass runs

| File | Role |
|---|---|
| `run.rs` | the pass body: scans each rewritable body into accesses, then elides every access a dominating, wider guard covers (`cover_gap` is the rule; `compute_elide` applies it) |
| `scan.rs` + `spine.rs` | one structured walk of a body, run twice over the same HIR: **Build** wires the block-granularity CFG through the kernel `StructuredBuilder` and records each straight-line index access in evaluation order, **Stamp** flips the guard of every access whose sequence number was elided |
| `access.rs` | `Access` records and `affine_of`, which reads the shared affine-shape recogniser in `affine.rs` (a literal, a bare local, or `local ± literal`, with an unsigned subtraction refused) and rejects a variable the body reassigns or takes the address of |
| `miss.rs` | the decision-journal verdicts |

The sequence number is identity enough across the two walks, so no node id is
carried through the CFG. A construct the builder refuses to wire bails the whole
function: a lost edge removes a predecessor, a node with fewer predecessors is
dominated by *more* blocks, and a guard would be elided under a block that does
not really run first. Bailing keeps every guard `Checked`.

## What it reaches that `bounds_dom` cannot

`bounds_dom` compares two guards for identity: it elides `a[i]` after `a[i]`, and
only for a compile-time-length receiver, whose guard names a constant and so
covers a whole row of same-capacity buffers. This tier compares two *offsets on a
shared induction* instead, so a stencil walking one index across a window —
`a[i + 2] = a[i] + a[i + 1]` — elides both narrow reads behind the wide write's
single guard, and it does so on a **runtime-length `T[]`**, whose guard length
`range` cannot fold statically and `bounds_dom` does not touch. LLVM cannot see
the coverage across the runtime guards; sema, with the induction's proven
non-negativity and the CFG dominance, can.

## Stamp and journal

The only durable output is `BoundsCheckPolicy::Elided`, on the same
`HirIndexExpr.check` / `HirLValue::Index.check` field [`range`](range.md) and
[`bounds-dom`](bounds-dom.md) write; codegen reads it at
`crates/3-codegen/axle_codegen_lowering/src/mem/index/gep.rs` unchanged. The
pass asks `relational::proven_nonneg_locals` for its non-negative locals, the door
that unions `index_signedness`'s literal seeds with the relational proof, so every
consumer shares one proof. It only ever writes `Elided` — an un-run pass, or any access it cannot
prove covered, keeps the conservative guard.

Every access the walk considered files one verdict in the decision journal: the
rule that covered it, or the closest condition that stopped a covering dominator.
A body the structured walk bailed on files one refusal of its own.

| Verdict | Condition |
|---|---|
| applied: `DominatingGuard` | a dominating guard on the same array and index variable covers the access |
| declined: another array | a dominating guard exists but on a different base |
| declined: another variable | a dominating guard on this array indexes a different variable |
| declined: dominator elided | the dominating access carries no guard of its own (rule 3) |
| declined: negative offset | the access's offset is below zero, so its lower bound is not established |
| declined: offset too narrow | the dominating guard covers a smaller offset (rule 4) |
| declined: not non-negative | the shared variable is not proven `>= 0` (rule 5) |
| declined: no dominator | no dominating access on this array guards the same variable |

## Guards

| Test | Pins |
|---|---|
| `crates/6-tools/axle_cli/tests/integration/bounds_redundancy_ir.rs` | reads `tests/samples/compile_pass/optimize/bounds_redundancy_covered.axle` against `bounds_redundancy_uncovered.axle`: both index one dynamic `i32[]` with the constant indices `{0, 1, 2}`, differing only in order, and the covered sample must carry strictly fewer `axle_panic_oob` traps |
| `tests/samples/compile_pass/optimize/bounds_redundancy_stencil.axle` | the affine `i + k` shape over a `for`-of range induction; it runs (`EXPECTED_EXIT: 21`) |
| `tests/samples/compile_pass/optimize/bounds_redundancy_rebound_index.axle` | rule 6's stability |
| unit tests in `bounds_redundancy/mod.rs` (the `covers` / `cover_gap` rule over hand-built dominator trees) and `scan/tests.rs` | the recognisers and the walk |
| `bounds_redundancy/access.rs`, `test_affine_of_rejects_a_reassigned_index_variable` | rule 6 at the line that enforces it |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Covering `D` elided by `unsafe { getUnchecked(…) }` | Never inherited: an already-`Elided` `D` records no reason (rule 3) | Would need a stamped reason on `Elided` to be trusted as a cover |
| Affine indices with a non-constant coefficient (`5 * i`) or `lit - local` | Untracked by `affine_of`; the access keeps its guard | `affine_of` in `bounds_redundancy/access.rs` would have to recognise the shape |
| Covers across two different induction variables (`a[i + 1]` against `a[j]`) | Not covered: rule 2 needs the same `v` | Would need a relation between `i` and `j`, the territory of [`../relational.md`](../relational.md) |
| Function containing a construct the CFG builder refuses to wire | Bails the whole function; every guard stays `Checked` | `bounds_redundancy/scan.rs` (the builder refusal path) |

## See also

- [range.md](range.md) — the interval tier
- [bounds-dom.md](bounds-dom.md) — the identical-guard tier
- [../relational.md](../relational.md) — the cross-variable tier
- [../../typing/bounds-analysis.md](../../typing/bounds-analysis.md) — the whole
  elision ladder
