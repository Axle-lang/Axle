# Memory lowering — `HirAllocStrategy` dispatch + GEPs + lifecycle

**What.** Every allocation, field and index access, and teardown the program performs, lowered from sema's stamped decisions.

**Why.** Memory bugs (leaks, double frees, out-of-bounds reads) are the costliest to find after the fact. Codegen emits the tier and the guard that sema chose, never a second decision.

**How.** `alloc/` handles allocation and release. `mem/` handles addresses, field and index access, and bounds guards. The table below routes each sub-topic to its page.

| Page | Covers |
|---|---|
| [`memory/allocation.md`](memory/allocation.md) | allocation dispatch, strategy table, zero-init decision, the constructor call, construct-in-place |
| [`memory/addressing.md`](memory/addressing.md) | field GEP, safe field access, index GEP, receiver classification, bounds guard, length source, address-of |
| [`memory/lifecycle.md`](memory/lifecycle.md) | array free, element cleanup, tier resolver, element byte size SSOT, slot reclaim, ownership transitions, weak refs, lifetime intrinsics, null discipline |

## Pipeline

```
HirExpr / HirStmt (sema-stamped)
        ├─ HirAllocStrategy ──┐
        ├─ HirIndexExpr.check ├─ codegen reads, emits no IR
        ├─ HirLenSource ──────┤
        └─ ownership fields ──┘
                 │
       hir_codegen dispatchers
                 │
          alloc / mem lowerers
                 │
            LLVM IR + calls
```

The dispatch reads stamped facts from the HIR; the lowerers emit the corresponding
IR sequences. Sema-stamped decisions (allocation tier, null discipline, bounds-check
elision) are read off the HIR fields, never re-derived by codegen (CONV-001).

## The cache hint, and the one decision codegen does take

`HirExprKind::Prefetch` (`mem/prefetch.rs`) is the exception that proves the
rule, and it is worth reading as one. Sema decided *which* gathers qualify and
*what address* to name — the node exists only where
[`gather_prefetch`](../../sema/transforms/gather-prefetch.md) minted it, its
child is that pass's place expression with the lookahead already clamped, and
the table's length arrives as a `HirLenSource` stamp on that child.

What is left is not a compile-time decision at all. Whether a hint pays is
settled by a number no compiler can hold: the last-level cache of the machine
**running** the program. Below it the line was already on its way and the
instruction is pure cost; above it the stall is the loop. Both directions cost enough that
the test cannot be skipped: it decides whether the feature helps at all. So the emission is guarded at run time:

```
  %bytes = <stamped length> * sizeof(elem)
  %llc   = call i64 @__axle_llc_bytes()
  br (%bytes >= %llc), prefetch.hint, prefetch.cont
```

Three things about that shape are load-bearing:

- **The host query is emitted once per function, in the entry block.** That
  block dominates every prefetch site and sits outside every loop by
  construction, so the body keeps a compare and a branch and no call. The
  placement is not an optimisation and must not be left to one: `-O1` is the
  default level and runs only the canonicalisation pipeline, which carries no
  LICM, so nothing there lifts a
  per-site call — and a call left in a gather loop costs more than emitting no hint at
  all, on a table the size test then declines to hint. The symbol
  is still declared `memory(none)`, which is what lets the rest of the
  comparison fold with it above `-O1`. A guard left in the body still answers
  correctly, so `axle_cli`'s `gather_prefetch_opt` asserts the placement on the
  emitted IR rather than on behaviour.
- **The comparison is signed.** Both sides are non-negative in any real program,
  and an extent large enough to have overflowed is nonsense whose hint should not
  fire — signed answers false there, where unsigned would read the wrap as an
  enormous table and hint on it.
- **The address carries no `inbounds`** (`Addressing::Hint`, `mem/index/plan.rs`).
  The index comes from the program's own data; under `inbounds` LLVM may assume
  it is in range and fold against that assumption, including deleting the bounds
  check the *real* access still needs — turning a clean trap into a wrong read,
  `D` iterations early. There is no bounds guard either: an out-of-range prefetch
  is architecturally a no-op, so a guard would spend a branch per iteration to
  prevent nothing, and a per-iteration branch is the one cost that would eat the
  win.

No branch weights are attached: which way the test goes is a property of the
host, not a static profile.

## See also

- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the dispatchers that route here
- [`../../sema/transforms/gather-prefetch.md`](../../sema/transforms/gather-prefetch.md) — the pass that mints the hint
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — runtime allocator design
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md) — tier semantics
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — what sema stamps

## Limits / Uncabled

Every stamped field this page names is read by the lowerer beside it. The
items that are not wired sit on their own pages:

| item | state | where it would plug in |
|---|---|---|
| release of locals a `try` withholds on an exception edge | built for a call site and a `throw` statement in a synchronous body; an allocation, an `await` and an `async fn` still leave the withheld locals unreleased when the exception leaves the frame | [`exceptions.md`](exceptions.md) |
| remaining allocation gaps | listed at the end of the page | [`memory/allocation.md`](memory/allocation.md) |
| remaining lifecycle gaps | listed at the end of the page | [`memory/lifecycle.md`](memory/lifecycle.md) |
