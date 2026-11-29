# `build-and-testing/` — faster compiler, harder testing

> Last review: 2026-11-29

| File | Subject | Status |
|---|---|---|
| [`INCREMENTAL_BUILD_18_05_2026.md`](INCREMENTAL_BUILD_18_05_2026.md) | query system at `FunctionId` granularity (fingerprints, red/green invalidation, disk cache) | a **first coarse slice exists** (`axle build --incremental`, a whole-artifact cache); the fine granularity does not. Ledger tracking `§15.2` |
| [`FUZZING_18_05_2026.md`](FUZZING_18_05_2026.md) | structured generators (`ast_gen` / `hir_gen` / `ty_gen`), `-O0` against `-O3` differential, triage scripts, coverage of the invariant catalogue | the byte-level targets and the two kernel oracles run; the four pieces of this plan do not. Ledger tracking `§15.3` |

Both have dates in their names; they keep them as long as the ledger cites them.

## What links them to `resource-audit/`

- The **typed generators** of `FUZZING` (§1) and those of the generated inputs of
  [`../resource-audit/05-entrees-et-oracle.md`](../resource-audit/05-entrees-et-oracle.md) answer the
  same need — build a value of a given type. Write them once.
- The **`-O0` against `-O3` differential** of `FUZZING` (§2) is a cousin of the invariance of the
  oracle's counters: `calls` must be equal at every level.
- The incremental build reduces the cost of a size sweep (a program recompiled per size if the size
  is compiled in; avoided if it arrives through `argv`, as the plan proposes).
