---
name: axle-region-codegen
description: "Home page of the codegen region (`axle_codegen`: the two exhaustive dispatchers, the lowerers, exceptions and exit releases, concurrency thunks, attributes and metadata, codegen units, object emission and the in-process linker). Standing missions: no fact derived from HIR shape, nothing told to LLVM stronger than sema proved, every label and symbol from its table, attributes and metadata emitted wherever a stamp licenses them, IR floors that only go down. Load first when emitted IR is wrong, invalid or slow, or a lowerer changes."
---

# Region: codegen

**Owns** `crates/3-codegen/axle_codegen_lowering/` (the lowerers, `labels`, `error`) and `crates/3-codegen/axle_codegen/` (`compiler`, `binary`).

**Contract.** **Sema decides, codegen transcribes.** Codegen reads stamped fields through `axle_codegen_lowering/src/read/`, emits through the kernel builder, and derives nothing.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-codegen` | pipeline, dispatch contract, lowering pages, optimisation pages, binary emission |
| `axle-hunt-codegen` | the array header contract, attribute plans, the two exception transports, codegen units |
| `axle-perf-codegen` | what LLVM is told and what it is not |
| `axle-region-kernels` | the guarded builder every lowerer assembles through |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- A `match` on a HIR kind lives in a declared dispatcher; anywhere else it is a decision that belongs in sema.
- Every rethrow tail is a `try` being left: it replays that `try`'s withheld level for the site the selector names, then hands the rest on.
- A launch a door refuses gives its arguments back through the reclaim function the launch passed.
- Raw pointer accesses reach LLVM untagged and `align 1`.
- The real build does not run the verifier; the fuzz target and the tests do.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Valid IR on every path, the same release statements on the clean and the unwind edge, no attribute or metadata without the stamp behind it. |
| **Performance** | For each hot function compare the raw and the optimised IR, name the attribute or the shape that is missing, and feed it from a stamp. Lower the IR floor row in the change that earned it. |
| **Consolidation** | Raw LLVM plumbing moves behind a kernel door. A size test or a shape test repeated here is a stamp sema owes (the stack-buffer threshold is one such test). |
| **Proof** | An IR test reading the raw module when the point is what codegen wrote, with a twin it must reject; `bench_ir_floor`; `module.verify()` in every codegen test. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `codegen`, `codegen · alloc`, `codegen · exceptions`, `linker`, `spawn`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| One slow program | `axle-guide-optimize`, then `axle-perf-codegen` |
| A sweep for pessimisations | `axle-guide-perf-hunt`, then `axle-perf-codegen` |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_codegen` and `cargo test -p axle_cli --test integration` (through `guard`)
- `axle build file.axle -O 0 --emit=llvm` and `-O 2 --emit=llvm-raw` / `--emit=llvm`; MCP `axle_llvm`, `axle_verify`
- `cargo run -p axle_internal_lint` for the reading-surface rules

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
