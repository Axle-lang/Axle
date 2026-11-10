---
name: axle-region-stdlib
description: "Home page of the standard library region (`axle_stdlib`: the `.axle` surface, its native half, the metadata blob and bitcode, the macros and the drift check). Standing missions: the surface and the native half in lock-step, generic collection bodies that release what they own on every path including a raise, the http client and the string-keyed containers balanced, hot collection paths that keep no avoidable guard, one naming convention. Load first when a stdlib method is added or fixed, a collection leaks or is slow, or a native symbol fails to link."
---

# Region: the standard library

**Owns** `crates/5-stdlib/axle_stdlib` (the `.axle` surface under `axle/`, its Rust half under `native/`, the build script), `axle_stdlib_macros`, and the drift check `crates/6-tools/axle_stdlib_drift`.

**Contract.** Axle code compiled by the compiler it ships with. It exercises ownership, generics, `unsafe` and FFI harder than any user program, and its bugs ship to every user. A stdlib bug is often a compiler bug in disguise.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-stdlib`, `axle-docs-public` | the module pages and the user-facing reference |
| `axle-guide-stdlib` | the change procedure: surface, native, prelude, metadata |
| `axle-hunt-stdlib` | mangling coherence, carried generic bodies, capacity against length |
| `axle-perf-runtime` | collection and string hot paths |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- The compiler binary embeds the stdlib bitcode and metadata at its own build: after a stdlib edit rebuild `axle_cli`, not only `axle_stdlib`.
- A generic body is compiled once against an abstract element and carried into each instance: what a pass stamps on a node must survive the carry.
- The unchecked accessors bypass element ownership; they are safe only for refcount-neutral access.
- The build script panics on any divergence between a `native fn` and its Rust export.
- A method or a free function: the surface convention decides, not taste.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Every collection method releases what it owns on every path, the raising one included. No narrowing of an `i64` size. No name that bypasses the mangling check without a reason. |
| **Performance** | Read the `-O 2` IR of each hot method like user code: a surviving bounds guard, a header reload, a scalar tail, an allocation per call. Fix it in the compiler when the body is right and the IR is not. |
| **Consolidation** | A native exists only where Axle cannot do the job. One shape for iteration, one for growth, one for upsert roles. |
| **Proof** | The stdlib test crate, the samples under `tests/samples/compile_pass/stdlib/` and `collections/`, the allocation balance of each, the freshness gate. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `stdlib`, `stdlib · net`, `stdlib · collections`, `stdlib · macros`, `generics × unwind`. Read the rows, then the entries (`axle-guide-roadmap`).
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

- `cargo build -p axle_stdlib -p axle_cli` then `cargo test -p axle_stdlib` (through `guard`)
- `axle build prog.axle -O 2 --emit=llvm` on a program that calls the method
- MCP `axle_stdlib_freshness`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
