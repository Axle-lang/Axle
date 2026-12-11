---
name: axle-region-hir
description: "Home page of the HIR region (`axle_hir_core`, `axle_hir`, `axle_common`, `axle_diagnostics`, `axle_sema_facts`): what it owns, where its knowledge lives, and its standing missions for correctness (one writer per fact, ids from allocators, the metadata schema version), performance (a missing optimisation is a missing field), consolidation (behaviour as methods on the owning type, facts in `axle_sema_facts` instead of re-derived) and proof. Load first when a change adds or reads a HIR field, a variant, an id, a shared constant or an ABI symbol."
---

# Region: the HIR and its vocabulary

**Owns** `crates/0-base/` (`axle_hir_core`, `axle_hir`, `axle_common`, `axle_diagnostics`) and `crates/2-sema/axle_sema_facts/`.

**Contract.** The HIR **carries decisions**. A fact a pass concludes is a field, written through its one `set_<fact>` door and read bare; tables grow through `push_*`; ids come from their allocator.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-sema` → `analyses/lowering-stamps.md` | every stamped field: who writes it, who reads it |
| `docs/internal/sema/lowering/ast-to-hir-contract.md` | what the HIR guarantees to its readers |
| `axle-hunt-hir` | sentinels, id minting, two writers, serialised layout drift |
| `axle-guide-layers` | what may depend on what |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- `TypeId(0)` is a sentinel; `HirNodeId(0)` is `HirNodeId::SYNTHETIC`, carried by every synthesised node, never minted and never a table key (`names_one_node()`).
- A serialised field needs a schema version bump and its line in `crates/0-base/axle_hir/src/stdlib_metadata/METADATA_VERSIONS.md`.
- A new field defaults to the safe direction, and its default must not equal a meaningful value by accident.
- A list a node carries (an unwind cleanup list, a withheld level) is visited by every pass that rebuilds the node.
- ABI symbols, labels and thresholds each have one home (`axle_common::abi`, `axle_codegen_lower::labels`, `axle_common::limits`).

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | No fact has two writers. No id is minted from a table length that has holes. No map keyed by `HirNodeId` outlives a pass that re-materialises nodes. |
| **Performance** | When codegen lacks a premise, the answer is a field stamped by sema, not a derivation in codegen. Keep visitors exhaustive and allocation-free on the hot walks. |
| **Consolidation** | A question about a value is a method on its type (`matched.scrutinised_local()`, `pattern.bound_locals()`). A fact several passes need lives in `axle_sema_facts`, computed once. |
| **Proof** | `node_id_uniqueness`, the fingerprint tests, the metadata round-trip, a unit test per new method. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `hir`, `abi`, `common`, `metadata`. Read the rows, then the entries (`axle-guide-roadmap`).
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

- `cargo test -p axle_hir -p axle_sema_facts -p axle_common` (through `guard`)
- `axle build file.axle --emit=hir`
- `cargo run -p axle_internal_lint` for the setter and id rules

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
