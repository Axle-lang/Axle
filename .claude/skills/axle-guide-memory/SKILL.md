---
name: axle-guide-memory
description: "Task-shaped entry into the Axle memory system — diagnosing a leak, a double-free or a wrong tier, deciding which tier a new construct should reach, following an allocation from the HIR variant to the runtime symbol, adding or changing an allocator, and reasoning about teardown order and refcount balance. Points at the tier pages, the ownership keywords and the flow lattice, the escape analyses, the destructive and recycler paths, and the runtime memory guarantees. Load when the question is how to change or debug allocation and teardown rather than what the model says."
---

# Axle — doing something about memory

The model itself is the area router's job (`axle-docs-memory` reads it whole).
This one is for the task: something is leaking, something was freed twice, a
value landed on the wrong tier, or a new construct needs a tier decided for it.

## The chain to follow, one link at a time

An allocation is decided **once**, in sema, and transcribed by codegen:

```
sema stamp  →  HIR variant          →  codegen  →  runtime symbol
alloc_routing  {Stack|Arena|Heap|Shared}Alloc  dispatch   __axle_* / axle_*
```

Diagnosing means finding the first link that disagrees with intent — never
adjusting the last one to compensate.

- @.claude/docs/memory/runtime/allocator-routing.md — the routing table from HIR variant to allocator, and who owns each decision.
- @.claude/docs/sema/analyses/lowering-stamps/allocation.md — the stamps that carry the tier and the fill-value shortcut.
- @.claude/docs/codegen/lowering/memory.md — the codegen half: strategy dispatch, GEPs, lifecycle.
- @.claude/docs/runtime/modules/memory.md — the runtime side of the same symbols, and the guarantees each one owes.

## Which tier should this site have got?

- @.claude/docs/memory/tiers/overview.md — the tiers side by side, and the decision as a stamped variant.
- @.claude/docs/memory/tiers/stack.md — `alloca` in the entry block, and the two paths that reach it.
- @.claude/docs/memory/tiers/arena.md — the thread-local bump allocator, its freelist, and the reset-to-mark protocol.
- @.claude/docs/memory/tiers/heap.md — the default `new T(...)` path and its deterministic teardown.
- @.claude/docs/memory/tiers/huge-alloc.md — why a statically large allocation swaps `malloc` for the huge-page allocator.
- @.claude/docs/memory/tiers/dynamic-arrays.md — `new T[count]` / `drop arr`, the buffer under every dynamic array.
- @.claude/docs/memory/tiers/shared-refcount.md — `Shared<T>`: the header, the atomic strong count, and when sema reaches for it.
- @.claude/docs/memory/ownership/escape-analysis.md — the pass that decides stack versus heap, and where it sits in the order.
- @.claude/docs/sema/transforms/escape-promote.md — the code face of that decision.

## A leak, a double-free, an unbalanced refcount

- @.claude/docs/memory/ownership/flow-lattice.md — the branch-aware fixpoint that catches use-after-move, double-move and refcount imbalance (E0501–E0506).
- @.claude/docs/memory/ownership/keywords.md — what the two optional parameter prefixes mean, and what the default (borrowed, read-only) buys.
- @.claude/docs/memory/ownership/transitions.md — `own ↔ Shared<T>` crossings, explicit operations rather than implicit conversions.
- @.claude/docs/memory/runtime/destructors.md — auto-invoked destructors, LIFO `defer`, RAII, and the synthetic `__dtor` a `drop()` member becomes.
- @.claude/docs/errors/codes/ownership-and-bounds.md — the diagnostics these rules emit, and what each one means.
- @.claude/docs/runtime/modules/native-ir-leaves.md — how runtime memory leaves are folded into user code, which is what makes a refcount hot path measurable.

The tools, cheapest first:

| Question | Tool |
|---|---|
| Does this program release what it allocates? | `axle build file.axle -O 0 --alloc-stats -o p.exe`, then run it: allocations against releases |
| Which body left storage acquired and undecided? | `AXLE_OWNERSHIP_AUDIT=1 axle check file.axle` (the pass refuses such a body as an internal error) |
| Which binding owns and is never released? | MCP `axle_own` |
| Which samples are known to leak, and why? | grep `// ALLOC_UNBALANCED:` under `tests/samples/compile_pass/`: one reason per family, each family a ledger entry |
| Did the fix hold for the whole corpus? | `cargo test -p axle_cli --test integration alloc_balanced -- --ignored`, through `guard` |

A sample that balances after a fix and still carries its marker fails the sweep: the fix removes
the markers and lowers the ceiling by as many. Load `axle-region-sema-passes` for where the
release is decided and what the kernel already guarantees.

## Adding or changing an allocator

- @.claude/docs/memory/runtime/block-cache.md — the thread-local size-classed LIFO recycler that intercepts matching `alloc` / `free` pairs.
- @.claude/docs/memory/runtime/abi-attributes.md — the LLVM parameter attributes sema computes and codegen stamps at the boundary.
- @.claude/docs/runtime/README.md — the crate layout behind those symbols, and the rule that keeps the ABI surface single-sourced.
- @.claude/docs/memory/philosophy.md — why there is no GC and no borrow checker, so a change can be judged against what replaces them.
