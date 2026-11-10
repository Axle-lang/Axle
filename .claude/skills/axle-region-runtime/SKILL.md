---
name: axle-region-runtime
description: "Home page of the runtime region (`axle_runtime`: allocators and block caches, shared refcount blocks, arena, exception slot, stackful tasks, coroutines, carriers, waits, threads; `axle_reactor`; `axle_tls`). Standing missions: every `unsafe` proved, atomics with a stated ordering, one release door per kind of value, the leaves on hot paths folded into user code, stress and per-platform tests. Load first for a crash inside the runtime, a link error on a runtime symbol, a data race, or a hot path in an `axle_*` symbol."
---

# Region: the runtime

**Owns** `crates/4-runtime/` (`axle_runtime`, `axle_reactor`) and `crates/5-stdlib/axle_tls`.

**Contract.** Every generated binary links it, and it is the most `unsafe`-dense code in the tree. Each `unsafe` block is a proof obligation checked against its callers; no panic crosses an `extern "C"` boundary.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-runtime` (`runtime/modules/concurrency/` is one page per question) | carriers, tasks, coroutines, waits, threads, limits |
| `axle-docs-concurrency`, `axle-docs-memory` | the model the runtime implements |
| `axle-hunt-runtime` | headers read from raw pointers, size classes, reentrancy, teardown order |
| `axle-perf-runtime` | hot leaves, the fold, allocator tiers |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- The four archives are separate targets and nothing builds them for you; a stale one links and lies.
- A value discarded on a path no statement reaches is released by `result_drop`, decoded once from the ABI discriminant.
- A count shared by two threads is atomic or it is wrong: the compiler decides plain or atomic per class, the runtime trusts it.
- An ABI symbol is a constant in `axle_common::abi`, declared once for both sides.
- A measured build redirects the allocator entries; a release the runtime performs itself is counted only if it has a redirect.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | No read before the pointer is checked, no size rounded differently on allocation and release, no thread-local touched after its destructor, no callback under a held lock. |
| **Performance** | A hot symbol is folded into user code or it costs a call: check the leaf registry and the `-O 2` IR. Keep the block caches and the task switch free of allocator calls. |
| **Consolidation** | One door per kind of release and per kind of wait. Offsets in assembly come from `offset_of!` constants. Platform arms share one contract and one test list. |
| **Proof** | Stress tests across threads, a switch test per platform arm, the staticlib freshness and completeness gates, the allocation counter seeing every release the runtime makes. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `runtime`, `concurrency`, `spawn`, `tls`, `reactor`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| One slow program | `axle-guide-optimize`, then `axle-perf-runtime` |
| A sweep for pessimisations | `axle-guide-perf-hunt`, then `axle-perf-runtime` |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor` then `cargo test -p axle_runtime` (through `guard`)
- `bash tools/watchdogs/check_staticlib_set_is_complete.sh`
- `axle profile prog.axle --top 20`; `--alloc-stats`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
