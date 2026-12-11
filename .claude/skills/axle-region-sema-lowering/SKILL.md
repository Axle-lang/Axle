---
name: axle-region-sema-lowering
description: "Home page of the sema lowering region (`hir_builder`, `hir_checks`, `error`, `assignability`): AST to HIR, the slot and argument coercion doors, narrowing, generics and stdlib class synthesis, the blocking checks and the diagnostics. Standing missions: every value crossing into a declared slot goes through one door, every refusal is an `E0xxx` with a real span and a sample, the unsafe gate is asked at single doors, the stamps codegen needs are written at lowering. Load first when a program is wrongly accepted or refused, a diagnostic is wrong, or a lowering rule changes."
---

# Region: sema lowering and checks

**Owns** `crates/2-sema/axle_sema_lowering/src/{hir_builder, lowering}`, `crates/2-sema/axle_sema_passes/src/hir_checks` and `crates/2-sema/axle_sema_core/src/{error, assignability}`.

**Contract.** User source becomes HIR here, and the first verdicts are taken. Nothing downstream recovers a fact lowering got wrong; an `Error` node reaching codegen is a compiler bug.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-sema` → `lowering/`, `checks/`, `typing/`, `pipeline/` | the contract, the context, the rules |
| `axle-docs-errors`, `axle-guide-diagnostic` | the catalogue and how a code is minted |
| `axle-hunt-sema-lowering` | scope doors, narrowing frames, instantiation keys, inline gates |
| `axle-guide-feature` | the order a construct is added in |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- A value meets a declared type at one door per boundary: `coerce::into_slot` for a `let`, a store, a `return`, a literal field; `coerce_call_args` for an argument. A coercion added to one and not the other is a bug in waiting.
- A signature read before its method is lowered types `self` as the value: never trust a pre-registered parameter type for the receiver.
- A struct method takes `self` as an address; where the struct is expected it is read through (`coerce::struct_value`).
- Narrowing is frame-scoped and a possibly-null reassignment clears it.
- The checks schedule is pinned by a test; a new check takes a row and a tier.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | No valid program refused, no invalid one accepted, no `Error` node past the checks. Every diagnostic carries a real span and its text comes from the message factories. |
| **Performance** | Lowering stamps what codegen would otherwise have to guess: length sources, index signedness, call effects, nullability. Compile time: no rescans of the program per declaration. |
| **Consolidation** | One coercion pipeline shared by every boundary. Scope pushes only through the context doors. A check is a `VerifyPass` that cannot rewrite. |
| **Proof** | A `compile_fail` sample for every code a page states (several codes have none), a `compile_pass` sample for every accepted form, the invariants suite for the order. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `sema · lowering`, `sema · checks`, `sema · traits`, `sema · generics`, `diagnostics`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| One slow program | `axle-guide-optimize`, then `axle-perf-sema` |
| A sweep for pessimisations | `axle-guide-perf-hunt`, then `axle-perf-sema` |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_sema_lowering -p axle_sema_core` for the unit tests, `cargo test -p axle_sema` for the pipeline tests, `invariants` and `samples` (through `guard`)
- `axle check file.axle`; the MCP `axle_check` and `axle_expect_fail`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
