---
name: axle-perf-sema
description: "Performance-hunt map of sema — the facts and HIR passes whose absence costs run time: value-range and relational proofs that would elide bounds, divisor and overflow guards; non-negativity, width and trip-count facts; effects (purity, nofree, may_throw) that unlock hoisting and attributes; escape and allocation placement; devirtualisation; and HIR transforms that are implicit but not exploited. Where to look, what the catalogue of missing facts already says, and how to confirm a refusal with the decision journal. Use when a benchmark keeps a guard, an allocation or a call that a proof could remove."
---

# Performance hunting in sema

Part of `axle-guide-perf-hunt`. Sema is where a missing **fact** is cheapest to supply: a stamped
field lets codegen drop a guard or tell LLVM something, and the proof is checkable and testable.
The sweep asks, per hot loop and per hot call: *which premise is missing, and is it
establishable?*

## Where the facts come from

- **Bounds and guards** — `hir_analyses/bounds/{range, relational, bounds_dom, …}` and `hir_analyses/arithmetic/div_guard` driving the kernel interval/relational/bounds engines; stamps `BoundsCheckPolicy`, `idx_signedness`, `HirLenSource`, `narrowing_fit`, div-guard verdicts. Catalogue section "the value and relation domain — the master key" in @.claude/roadmap/optimisations.md.
- **Effects** — `hir_analyses/effects/{purity, nofree, termination, may_throw, call_effects, cold_fn, tail_call}` → `memory(...)`, `nofree`, `nosync`, `willreturn`, tail calls, exception polls.
- **Memory placement** — `hir_passes/memory/{escape, unzeroed_alloc}` + `hir_analyses/memory/{alloc_routing, thread_locality}` → tier, zeroing, atomic vs plain refcount.
- **Loops** — `hir_analyses/loops` and `hir_passes/loops/*` (trip count, unroll, vectorise, hoist, gather prefetch, monotonic break).
- **Numeric and redundancy** — const fold, CSE, strength reduction, arithmetic folds.
- **Dispatch** — devirtualisation of trait and class calls; the sole-body analysis.

## How to hunt

1. For a hot loop or call, `axle build f.axle -O 2 --emit=decisions` (or `axle_why summary`, then `not:<subject>`): every **refusal** names its `Blocker` and `what_would_unblock()`. A distribution by blocker (`by_blocker`) tells you which missing premise buys the most.
2. Check the premise against the catalogue: is it listed (with its prerequisite), listed as **refused**, or new?
3. Decide whether it is *establishable*: what is the invariant, which pass owns it, what must hold for it to be sound under **wrapping** arithmetic, aliasing through `Borrowed` params, `unsafe`, and generics? (`axle-hunt-sema-analyses` for the pitfalls.)
4. Attribute with `axle_matrix` at `stage=hir` — LLVM may fold the same thing and hide whether sema did it.
5. Measure: the IR floor row, the bench, the instruction count.

## Missing-fact shapes worth probing in every sweep

- A guard LLVM cannot discharge because the **relation** between the index and the length is not stamped (`i < a.length` guarded, `i - 1 >= 0` not).
- **Non-negativity already proven** but not emitted, so a signed magic-number division keeps its sign fix.
- A **width** proof (`trunc nsw` where the operand provably fits) and its round-trip removal.
- A **trip count** that is provable but not stamped, so a short loop gets vectorised or unrolled badly.
- A **postcondition** of a pure predicate (`if (!fits(buf, off, len)) { throw }`) that establishes bounds for the rest of the body and nobody reads it.
- A call whose callee is proven non-throwing / `nofree` / pure but the caller still polls, reloads or spills around it.
- A heap allocation proven confined that is not promoted, or a `new T[n]` fully overwritten that is still zeroed.
- Refcount traffic on a class proven thread-local that is still atomic; a retain/release pair that cancels across a call.
- A virtual call with a single implementer.
- A `catch` chain built as O(subclasses) comparisons where a tag switch is O(1).

## Census

- `Grep` `BoundsCheckPolicy::(Checked|Elided|Waived)` writers and readers; `Grep` `Blocker::` variants and their `what_would_unblock`.
- `Grep` `// .*not (yet )?(proved|stamped)|Limits / Uncabled` in the analysis docs for known gaps.
- The decision journal across the whole benchmark set (`axle_why summary` per bench) to rank blockers globally.

## Constraints

Every new proof ships with: the soundness argument, a unit test that fails for the unsound variant, a real sample, the IR-floor ratchet, and the doc page in the same commit. Never stamp what is only usually true.

## Reports

`.claude/audit/perf/PERF_SEMA_<analysis_or_pass>_<YYYY-MM-DD>.md`, following the seven sections in `axle-guide-perf-hunt`.
