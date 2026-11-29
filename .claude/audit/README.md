# `.claude/audit` — the campaigns, filed by theme

> **Pruned on 9 October 2026.** Sixteen records were removed: the campaigns whose subject is
> delivered or past **and** whose every open finding has a home in the ledger. A report that
> **maps invariants**, **verifies a contract** or **carries a design** stays: its argument has
> no other carrier, and a residue that would live only in a deleted record would be a lost residue.

> Last review: 2026-11-29

## What this folder is, and is not

These records are **dated snapshots**. Work is not taken here: it is taken in the live ledgers,
[`roadmap/README.md`](../roadmap/README.md) for correctness and [`roadmap/optimisations.md`](../roadmap/optimisations.md)
for performance. A record keeps what a ledger cannot carry — the argument: why it is a risk,
which form of test closes it, what was tried and dropped.

Corollary: **a residue that lives only in a record is a lost residue.** When a campaign is
handled, its open findings move up to the ledger and the record disappears.

## The three folders that are not themes

Most folders file **audit campaigns**: someone re-read part of the compiler and drew findings from
it. Three do not do that. They are the steps of one path, and the path is what separates them,
not a classification by subject:

```
  reviews/      →   decisions/   ou   proposals/   ou   roadmap/
  ce qu'on a        ce qui est        ce qui est      le travail
  observé           tranché           conçu           à prendre
```

A user writes thousands of lines of Axle and reports what it cost them
([`reviews/`](reviews/README.md)). Each finding then leaves through one door only: a decision that is
not reopened ([`decisions/`](decisions/README.md)), a plan precise enough to be executed
([`proposals/`](proposals/README.md)), a ledger entry — or nothing, because verification refuted it.

This is the only description of that boundary: the README of each of the three says only what its
folder contains, and what to know before believing it.

## The themes

| Folder | Contents | Verified against the tree |
|---|---|---|
| `contract/` | sema↔codegen contracts: which fact sema stamps, which codegen site reads it, and the channel through which the two would diverge | **yes** (2026-09-14) |
| `architecture/` | structure of `hir_builder` and `hir_codegen`: what codegen still decides, the cut of folders and files, the AST ↔ HIR vocabulary — three records, each pointed to by its ledger entries (`§552` to `§559`, `§623` and `§881`) | **yes** (2026-11-11) |
| `concurrency/` | lowering of `spawn` / coroutines / `await`, async unwind and teardown — a map of invariants, not a list of bugs | **yes** (2026-09-14) |
| `diagnostics/` | coverage of the `E0xxx` catalogue, hints, **uniformity of the wording of messages** | **yes** (2026-08-09) |
| `perf/sema-hir/` | HIR passes, one record per family — **read its README first**: it carries the map of what remains | **yes** (2026-08-31) |
| `perf/{codegen,linker,runtime}/` | IR emission, link editing, `libaxle_runtime` — each record is an open subject that no entry of `optimisations.md` carries | **yes** (2026-08-31) — the `file:line` references have drifted, they are location hints |
| [`proposals/`](proposals/README.md) | plans **not built**, one folder per subject, each with its README: `resource-audit/` (memory and CPU), `agent-tooling/` (MCP, project intelligence), `editor-lsp/`, `build-and-testing/`, `codegen/`, `memory/`, `concurrency/`, `language/`, `types-and-contracts/`, `annotations/` | the status is at the head of each plan |
| [`decisions/`](decisions/README.md) | the **register**: what is decided and not reopened, and where the argument of each lives | **yes** (2026-09-14) |
| [`reviews/`](reviews/README.md) | the language review seen from a project that uses it: the series of 14 October (summary and six annexes, 05 and 07 withdrawn on 8 November), the RFC of 3 November (PDF) and two surface reviews of 5 November; the index says the age of each and what was withdrawn | **yes** (2026-11-07), on the perishable points |
| `AXLE_PERF_DEBUG_GUIDE.md` | living documentation (LLVM inspection, profiling, debugging), not an audit — stays at the root, referenced by the roadmap and by the `axle-guide-docs` and `axle-guide-optimize` skills | — |

## Severities

`S1` crash / UB / memory corruption / miscompile — `S2` logic bug or architecture violation —
`S3` convention / debt — `S4` nit.
