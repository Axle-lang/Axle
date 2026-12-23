---
name: axle-perf-codegen
description: "Performance-hunt map of codegen — what Axle tells LLVM and what it fails to: function and parameter attributes (`noundef`, `nonnull`, `dereferenceable`, `noalias`, `readonly`, `memory(...)`, `nofree`, `willreturn`, `nounwind`), load/store metadata (`!tbaa`, `!range`, `!invariant.load`, `!nonnull`, `!align`, `!prof`, `!unpredictable`), loop metadata and lifetimes, GEP and `nsw/nuw/inbounds` flags, tail calls, IR shapes that defeat mem2reg/SROA/GVN/LICM/vectorisation, and codegen-unit and bitcode-fold effects on inlining. Use when the `.ll` shows redundant loads/stores, missing attributes or shapes LLVM cannot optimise."
---

# Performance hunting in codegen

Part of `axle-guide-perf-hunt`. Codegen **projects** sema's stamps into LLVM. The sweep asks two
questions of every projection: *is a sound fact being dropped on the floor?* (missed information)
and *is the emitted shape one LLVM cannot optimise?* (form). It must never turn a "usually true" into
a claim — overstating `dereferenceable`, `noalias` or `!range` is UB (`axle-hunt-codegen`).

## Read first

- @docs/internal/codegen/optimization/overview.md (the layout: `attrs/`, `metadata/`, `intrinsics/`), `attrs-fn.md`, `attrs-param.md`, `metadata.md` (its **load metadata catalogue** and **Limits / Uncabled**), `tbaa.md`, `branch-weights.md`, `runtime-attrs.md`, `lifetime-fn.md`, `const-div.md`.
- @docs/public/optimisations/llvm-attributes.md — what users are told is emitted; any divergence is a doc bug or a gap.
- @docs/internal/codegen/lowering/ (memory, loops, calls) for the shapes.
- `axle-hunt-codegen` for what must not be over-claimed.

## The coverage matrix to fill (Section 4 of the report)

For each construct, record **should / does / impact**. Probe at least:

| Construct | Candidates to check |
|---|---|
| Owned / borrowed pointer params | `nonnull`, `noundef`, `dereferenceable(N)`, `align`, `noalias` (lone `own`), `readonly` where **proved** (never from `Borrowed` alone), `nocapture`/`captures` |
| Return values | `nonnull`, `noundef`, `noalias` on a fresh allocation, `dereferenceable` on allocator returns; value claims disabled when `may_throw` |
| Functions | `nounwind`, `willreturn`, `mustprogress`, `nofree`, `nosync`, `memory(none/read/argmem)`, `alwaysinline`/`inlinehint`/`noinline` (cold, outlined tails), `cold` |
| Loads/stores | `!tbaa` (note: no char node), `!range` from proven intervals, `!invariant.load` (headers, vtables), `!nonnull`, `!align`, `!noundef` |
| Arrays | header length reads, `inbounds` GEPs, `nsw` on index arithmetic, one unsigned compare for both bounds |
| Loops | `!llvm.loop` (vectorise enable/disable, unroll count, trip count, `mustprogress`), `!prof` weights, `!unpredictable` |
| Locals and temporaries | `llvm.lifetime.start/end` bounds, entry-block allocas, SROA-friendly aggregates |
| Calls | tail-call marker (`musttail`/`tail`), calling convention (`fastcc`), by-value aggregates vs pointers, exception poll after the call, `noreturn` for aborting paths |
| Arithmetic | `nsw/nuw` only where the language says wrap is impossible; strength reduction already done in sema; fast-math flags per `FpMode`; divisor guards |
| Allocation | `allocsize`, `allockind`, `alloc-family`, size and alignment claims, `calloc` vs `malloc` + `memset` |

## Shapes that defeat LLVM — the form checklist

- An alloca whose address escapes into a call, so it is never promoted.
- A loop-carried value routed through memory (a field store/load each iteration) where a local would do.
- A guard emitted per element inside a loop whose bound is the guard's own limit.
- Two loads of the same header/length separated by a call LLVM cannot prove pure.
- A `select` of two loads, a PHI of a boxed nullable, an `{ i1, i64 }` crossing a call boundary.
- Stdlib or runtime bodies **not visible** (opaque archive call) in a hot loop: see the leaf fold in `axle-perf-runtime`.
- Whole-program effects: with several codegen units each unit sees only its own bodies; the stdlib/runtime bitcode is folded **by need**, so an inlinable body missing from the fold list is a call.

## How to hunt

`-O 0 --emit=llvm-raw` vs `-O 2 --emit=llvm` for each hot function; `grep:` the instructions with `axle_llvm`; follow a suspicious value back to its node with `axle_why ir:<ssa-name>`; check the `decisions` refusals the attributes depend on; and confirm every candidate against the sema stamp that would feed it — if none exists, the fix is in `axle-perf-sema`, not here.

## Constraints

Each emitted claim has a named sema field as its source (CONV-001) and the IR-text guard (`axle_cli/tests/integration/*_ir.rs`) that reads it; `module.verify()` (via `axle_verify`) must stay clean; the IR floor ratchets in the same change.

## Reports

`.claude/audit/perf/PERF_CODEGEN_<subfolder>_<YYYY-MM-DD>.md` (`attrs`, `metadata`, `mem`, `loops`, `exceptions`, `compiler_units`), following the seven sections in `axle-guide-perf-hunt`.
